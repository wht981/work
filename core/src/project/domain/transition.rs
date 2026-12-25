//! 生命周期与交付核对。交付证据只经只读端口查询。
use super::ports::{AcceptanceQuery, DeliveryFact, DeliveryQuery, ReturnQuery};
use super::{
    basis, check_id, check_revision, conflict, invalid, port_outcome, store, Failure, PortResult,
    ProjectDomain, PHASE_ACTIVE, PHASE_CANCELLED, PHASE_COMPLETED, PHASE_PENDING, PHASE_REVIEW,
};
use handoff::api::project::{ChangeTask, Task};

impl ProjectDomain<'_> {
    fn verify_delivery(
        &self,
        task_id: &str,
        delivery_id: &str,
        version: &str,
        revision: i64,
    ) -> PortResult<DeliveryFact> {
        let fact = port_outcome(
            self.delivery.check_delivery(&DeliveryQuery {
                delivery_id: delivery_id.to_string(),
                task_id: task_id.to_string(),
                version: version.to_string(),
                delivery_revision: revision,
            }),
            "缺交付提供方",
        )?;
        if fact.version != version {
            return basis("交付版本不匹配");
        }
        if !fact.task_ids.iter().any(|t| t == task_id) {
            return basis("交付不含该任务");
        }
        if fact.revision != revision {
            return basis("交付修订不匹配");
        }
        Ok(fact)
    }

    pub fn change_task(&self, actor: &str, req: &ChangeTask) -> PortResult<Task> {
        let task_id = check_id(&req.task_id, "taskId")?;
        check_revision(req.expected_revision, "expectedRevision")?;
        let intent = req.intent.as_str();
        const INTENTS: [&str; 10] = [
            "start", "pause", "resume", "submit", "return", "complete", "cancel", "reopen",
            "archive", "restore",
        ];
        if !INTENTS.contains(&intent) {
            return invalid(format!("未知 intent {intent}"));
        }
        if req.basis_revision.is_some() && req.basis_id.is_none() {
            return invalid("依据引用与修订成对传");
        }
        self.write(actor, "ChangeTask", req, |tx| {
            let row = Self::live_task(tx, &task_id)?;
            if row.task.revision != req.expected_revision {
                return conflict("任务修订已变化");
            }
            let mut row = row;
            let phase = row.task.phase.clone();
            let mut changed = true;
            match intent {
                "archive" | "restore" => {
                    if req.reason.is_some() || req.basis_id.is_some() || req.version.is_some() {
                        return invalid("归档或恢复不接受额外字段");
                    }
                    let archived = intent == "archive";
                    if row.task.archived == archived {
                        changed = false;
                    } else {
                        row.task.archived = archived;
                    }
                }
                "cancel" => {
                    if req.basis_id.is_some() || req.version.is_some() {
                        return invalid("取消不接受依据字段");
                    }
                    if !matches!(phase.as_str(), PHASE_PENDING | PHASE_ACTIVE | PHASE_REVIEW) {
                        return invalid("当前阶段不能取消");
                    }
                    let reason = req.reason.as_deref().map(store::trim_owned);
                    match reason {
                        Some(reason) if !reason.is_empty() => {
                            row.task.phase = PHASE_CANCELLED.to_string();
                            row.task.paused = false;
                            row.task.reason = Some(reason);
                        }
                        _ => return basis("取消须明确原因"),
                    }
                }
                "reopen" => {
                    if req.reason.is_some() || req.basis_id.is_some() || req.version.is_some() {
                        return invalid("重开不接受额外字段");
                    }
                    if !matches!(phase.as_str(), PHASE_CANCELLED | PHASE_COMPLETED) {
                        return invalid("仅已完成或已取消可重开");
                    }
                    // 显式重开：清除当前依据与暂停位，保留历史及归档位。
                    row.task.phase = PHASE_PENDING.to_string();
                    row.task.paused = false;
                    row.task.version = None;
                    row.task.delivery_id = None;
                    row.task.decision_id = None;
                    row.task.reason = None;
                    row.delivery_revision = None;
                    row.returned = false;
                }
                "pause" | "resume" => {
                    if req.basis_id.is_some() || req.version.is_some() {
                        return invalid("暂停或恢复不接受依据字段");
                    }
                    if intent == "resume" && req.reason.is_some() {
                        return invalid("恢复不接受 reason");
                    }
                    if !matches!(phase.as_str(), PHASE_PENDING | PHASE_ACTIVE | PHASE_REVIEW) {
                        return invalid("当前阶段不能暂停或恢复");
                    }
                    if intent == "pause" {
                        let reason = req.reason.as_deref().map(store::trim_owned);
                        match reason {
                            Some(reason) if !reason.is_empty() => {
                                if row.task.paused {
                                    changed = false;
                                } else {
                                    row.task.paused = true;
                                    row.task.reason = Some(reason);
                                }
                            }
                            _ => return invalid("暂停须 reason"),
                        }
                    } else if !row.task.paused {
                        changed = false;
                    } else {
                        row.task.paused = false;
                    }
                }
                _ => {
                    if row.task.paused {
                        return Err(Failure::Paused);
                    }
                    match intent {
                        "start" => {
                            if req.version.is_some() || req.reason.is_some() {
                                return invalid("接手不接受 version 或 reason");
                            }
                            let from_returned_review = phase == PHASE_REVIEW && row.returned;
                            if phase != PHASE_PENDING && !from_returned_review {
                                return invalid("当前阶段不能接手");
                            }
                            let basis_id = req.basis_id.as_deref().map(store::trim_owned);
                            match (basis_id, req.basis_revision) {
                                (Some(id), Some(revision)) if !id.is_empty() => {
                                    check_revision(revision, "basisRevision")?;
                                }
                                _ => return basis("缺实际开始或明确接手依据"),
                            }
                            // 新一轮接手清空上一轮当前依据。
                            row.task.phase = PHASE_ACTIVE.to_string();
                            row.task.version = None;
                            row.task.delivery_id = None;
                            row.task.decision_id = None;
                            row.task.reason = None;
                            row.delivery_revision = None;
                            row.returned = false;
                        }
                        "submit" => {
                            if req.reason.is_some() {
                                return invalid("提交不接受 reason");
                            }
                            if phase != PHASE_ACTIVE {
                                return invalid("仅进行中可提交验收");
                            }
                            let delivery_id = req.basis_id.as_deref().map(store::trim_owned);
                            let version = req.version.as_deref().map(store::trim_owned);
                            match (delivery_id, version, req.basis_revision) {
                                (Some(d), Some(v), Some(r)) if !d.is_empty() && !v.is_empty() => {
                                    check_revision(r, "basisRevision")?;
                                    self.verify_delivery(&task_id, &d, &v, r)?;
                                    row.task.phase = PHASE_REVIEW.to_string();
                                    row.task.delivery_id = Some(d);
                                    row.task.version = Some(v);
                                    row.delivery_revision = Some(r);
                                }
                                _ => return basis("提交须带交付引用、版本与修订"),
                            }
                        }
                        "return" => {
                            if req.version.is_some() {
                                return invalid("退回不接受 version");
                            }
                            if phase != PHASE_REVIEW {
                                return invalid("仅待验收可退回");
                            }
                            if row.returned {
                                return basis("本轮已退回，等重新接手");
                            }
                            let decision_id = req.basis_id.as_deref().map(store::trim_owned);
                            let reason = req.reason.as_deref().map(store::trim_owned);
                            match (decision_id, reason) {
                                (Some(d), Some(r)) if !d.is_empty() && !r.is_empty() => {
                                    let delivery_id =
                                        row.task.delivery_id.clone().ok_or_else(|| {
                                            Failure::Basis("缺交付引用".to_string())
                                        })?;
                                    let version =
                                        row.task.version.clone().ok_or_else(|| {
                                            Failure::Basis("缺交付版本".to_string())
                                        })?;
                                    let fact = port_outcome(
                                        self.delivery.check_return(&ReturnQuery {
                                            decision_id: d.clone(),
                                            delivery_id,
                                            task_id: task_id.clone(),
                                            version,
                                        }),
                                        "缺决定提供方",
                                    )?;
                                    if !fact.returned {
                                        return basis("决定不是有效退回");
                                    }
                                    row.returned = true;
                                    row.task.decision_id = Some(d);
                                    row.task.reason = Some(r);
                                }
                                _ => return basis("退回须带生效决定与原因"),
                            }
                        }
                        "complete" => {
                            if req.reason.is_some() {
                                return invalid("完成不接受 reason");
                            }
                            if row.task.review_required {
                                if req.basis_id.is_some() || req.version.is_some() {
                                    return invalid("需验收任务的完成依据以登记交付为准");
                                }
                                if phase != PHASE_REVIEW {
                                    return invalid("需验收任务仅在待验收可完成");
                                }
                                if row.returned {
                                    return basis("已退回，等重新接手");
                                }
                                let delivery_id = row
                                    .task
                                    .delivery_id
                                    .clone()
                                    .ok_or_else(|| Failure::Basis("缺交付引用".to_string()))?;
                                let version = row
                                    .task
                                    .version
                                    .clone()
                                    .ok_or_else(|| Failure::Basis("缺交付版本".to_string()))?;
                                let delivery_revision = row
                                    .delivery_revision
                                    .ok_or_else(|| Failure::Basis("缺交付修订".to_string()))?;
                                // F 行：核对交付、对象、版本、标准、有效决定及各自修订。
                                let fact = port_outcome(
                                    self.delivery.check_acceptance(&AcceptanceQuery {
                                        delivery_id,
                                        task_id: task_id.clone(),
                                        version,
                                        criteria: row.task.criteria.clone(),
                                    }),
                                    "缺验收提供方",
                                )?;
                                if fact.delivery_revision != delivery_revision {
                                    return basis("交付修订已变化");
                                }
                                if fact.decisions.is_empty()
                                    || !fact.decisions.iter().all(|d| d.accepted)
                                {
                                    return basis("必需判断未全部有效验收");
                                }
                                row.task.phase = PHASE_COMPLETED.to_string();
                            } else {
                                match phase.as_str() {
                                    PHASE_ACTIVE => {
                                        // 无需人工验收：以事先约定且经核实的完成依据直接结束。
                                        let delivery_id =
                                            req.basis_id.as_deref().map(store::trim_owned);
                                        let version = req.version.as_deref().map(store::trim_owned);
                                        match (delivery_id, version, req.basis_revision) {
                                            (Some(d), Some(v), Some(r))
                                                if !d.is_empty() && !v.is_empty() =>
                                            {
                                                check_revision(r, "basisRevision")?;
                                                self.verify_delivery(&task_id, &d, &v, r)?;
                                                row.task.delivery_id = Some(d);
                                                row.task.version = Some(v);
                                                row.delivery_revision = Some(r);
                                            }
                                            _ => return basis("完成须带事先约定且经核实的依据"),
                                        }
                                    }
                                    PHASE_REVIEW => {
                                        if req.basis_id.is_some() || req.version.is_some() {
                                            return invalid("完成依据以登记交付为准");
                                        }
                                        if row.returned {
                                            return basis("已退回，等重新接手");
                                        }
                                        let d = row.task.delivery_id.clone().ok_or_else(|| {
                                            Failure::Basis("缺交付引用".to_string())
                                        })?;
                                        let v = row.task.version.clone().ok_or_else(|| {
                                            Failure::Basis("缺交付版本".to_string())
                                        })?;
                                        let r = row.delivery_revision.ok_or_else(|| {
                                            Failure::Basis("缺交付修订".to_string())
                                        })?;
                                        self.verify_delivery(&task_id, &d, &v, r)?;
                                    }
                                    _ => return invalid("当前阶段不能完成"),
                                }
                                row.task.phase = PHASE_COMPLETED.to_string();
                            }
                        }
                        _ => unreachable!(),
                    }
                }
            }
            if !changed {
                return Ok(row.task);
            }
            row.task.revision += 1;
            Self::save_task(tx, &row)?;
            Self::emit_task(tx, &task_id, row.task.revision, intent)?;
            Ok(row.task)
        })
    }
}
