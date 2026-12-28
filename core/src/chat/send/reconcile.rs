use super::ReconcileResult;
use crate::chat::{
    err, iso8601, need_external_read, need_read, non_empty, persist_err, principal_key,
    AttemptState, Chat, ChatAuth, ChatExecutionPort, ChatHarnessPort, ChatResult, FrozenSend,
};
use handoff::api::code;
use rusqlite::{params, OptionalExtension};

impl<H: ChatHarnessPort, E: ChatExecutionPort> Chat<'_, H, E> {
    fn attempt_state(&self, request_id: &str) -> ChatResult<Option<(AttemptState, i64, bool)>> {
        let row: Option<(String, i64, bool)> = self
            .db
            .query_row(
                "SELECT state,revision,writer FROM chat_attempts WHERE request_id=?",
                [request_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(persist_err)?;
        Ok(row.and_then(|(state, revision, writer)| {
            AttemptState::parse(&state).map(|s| (s, revision, writer))
        }))
    }

    /// 对未知尝试的一次主动只读核对：核对原路由仍归本 Chat 且身份/代次与
    /// 冻结一致；先持久登记操作标识 Q 再至多查一次，撤权/到期/归属不匹配
    /// 时登记后零查，重复 Q 只读本地结果；accepted 不再查受理。
    pub fn reconcile(
        &mut self,
        auth: &ChatAuth,
        request_id: &str,
        query_id: &str,
    ) -> ChatResult<ReconcileResult> {
        const ACTION: &str = "ReconcileAttempt";
        need_read(auth)?;
        need_external_read(auth)?;
        non_empty(request_id, "requestId", ACTION)?;
        non_empty(query_id, "queryId", ACTION)?;
        let (state_raw, owner_principal): (String, String) = self
            .db
            .query_row(
                "SELECT state,principal FROM chat_attempts WHERE request_id=?",
                [request_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(persist_err)?
            .ok_or_else(|| crate::chat::actions::missing_target(ACTION, "requestId"))?;
        // R2: 核对原尝试所属主体（含 actor/account/profile），跨主体不得核对或应用回执。
        if owner_principal != principal_key(auth) {
            return Err(err(
                code::REQUEST_MISMATCH,
                "原尝试不属于当前调用主体，拒绝跨主体核对。",
                Some(ACTION.to_string()),
                &["使用原提交主体", "不泄露他人尝试"],
            ));
        }
        let state = AttemptState::parse(&state_raw).ok_or_else(|| persist_err("未知尝试状态"))?;
        if state != AttemptState::Unknown {
            return Ok(ReconcileResult {
                state,
                queried: false,
            });
        }
        let queried_before: bool = self
            .db
            .prepare("SELECT 1 FROM chat_queries WHERE query_id=?")
            .and_then(|mut s| s.exists([query_id]))
            .map_err(persist_err)?;
        if queried_before {
            return Ok(ReconcileResult {
                state,
                queried: false,
            });
        }
        let frozen_json: Option<String> = self
            .db
            .query_row(
                "SELECT frozen FROM chat_attempts WHERE request_id=?",
                [request_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(persist_err)?;
        let Some(frozen_json) = frozen_json else {
            return Err(crate::chat::actions::missing_target(ACTION, "requestId"));
        };
        let frozen: FrozenSend = serde_json::from_str(&frozen_json).map_err(persist_err)?;
        // 先登记 Q：之后无论零查、撤权、换代还是只读失败，同号重放都不再查。
        self.db
            .execute(
                "INSERT INTO chat_queries VALUES(?,?,?)",
                params![query_id, request_id, iso8601(self.harness.now())],
            )
            .map_err(persist_err)?;
        // 原路由必须仍属本 Chat，且环境/账户/档案/模型/连接代次与冻结一致；
        // 归属或代次不符按降级零外调，保留原尝试状态。
        let route_matches = self
            .harness
            .route(&frozen.route_id)
            .map(|r| {
                r.belongs_to(&frozen.chat_id, &frozen.route_id)
                    && r.harness_id == frozen.harness_id
                    && r.source_id == frozen.source_id
                    && r.account_id == frozen.account_id
                    && r.profile_id == frozen.profile_id
                    && r.model_id == frozen.model_id
                    && r.generation == frozen.generation
            })
            .unwrap_or(false);
        if !route_matches {
            return Ok(ReconcileResult {
                state,
                queried: false,
            });
        }
        // 撤权、到期或无安全读取路径时零查。
        if !self.harness.read_live(&frozen.grant_key()) {
            return Ok(ReconcileResult {
                state,
                queried: false,
            });
        }
        // 定向核对只接收原请求的回执。其他请求的证据留给独立观测或其自身核对。
        if let Some(receipt) = self
            .exec
            .reconcile(&frozen, query_id)
            .filter(|receipt| receipt.request_id == request_id)
        {
            self.record_receipt(&receipt, Some(&frozen))?;
        }
        let (state, _, _) = self.attempt_state(request_id)?.expect("attempt exists");
        Ok(ReconcileResult {
            state,
            queried: true,
        })
    }
}
