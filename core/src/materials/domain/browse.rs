//! 仅在同一材料的已留存版本之间计算差异。
use super::access::{require_source_owner, AccessTarget};
use super::catalog::{fetch_material, fetch_source, fetch_version};
use super::versions::{MAX_TEXT_BYTES, OVER_LIMIT};
use super::{check_id, db_err};
use crate::materials::{
    invalid, missing, BrowseEntry, BrowseView, ContentDiff, Failure, MaterialsDomain, PortResult,
    KIND_BINARY, KIND_TEXT, STATE_AVAILABLE, STATE_REVOKED,
};
use handoff::api::files::{BrowseMaterials, Material, MaterialVersion};
use rusqlite::{params, Connection, OptionalExtension};

fn diff_counts(from: &str, to: &str) -> (usize, usize, bool) {
    if from == to {
        return (0, 0, true);
    }
    let a: Vec<char> = from.chars().collect();
    let b: Vec<char> = to.chars().collect();
    let lcs = if a.len().saturating_mul(b.len()) > 4_000_000 {
        let prefix = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
        let suffix = a
            .iter()
            .rev()
            .zip(b.iter().rev())
            .take_while(|(x, y)| x == y)
            .count()
            .min(a.len().saturating_sub(prefix))
            .min(b.len().saturating_sub(prefix));
        prefix + suffix
    } else {
        let mut prev = vec![0usize; b.len() + 1];
        let mut cur = vec![0usize; b.len() + 1];
        for ca in &a {
            for (j, cb) in b.iter().enumerate() {
                cur[j + 1] = if ca == cb {
                    prev[j] + 1
                } else {
                    prev[j + 1].max(cur[j])
                };
            }
            std::mem::swap(&mut prev, &mut cur);
        }
        prev[b.len()]
    };
    (b.len() - lcs, a.len() - lcs, false)
}

impl MaterialsDomain<'_> {
    pub fn browse_materials(&self, req: &BrowseMaterials) -> PortResult<BrowseView> {
        let source_id = check_id(&req.source_id, "sourceId")?;
        if let Some(mid) = &req.material_id {
            check_id(mid, "materialId")?;
        }
        if let Some(ids) = &req.version_ids {
            if ids.is_empty() || ids.len() > 2 {
                return invalid("versionIds 只能指定 1 或 2 个版本");
            }
            for id in ids {
                check_id(id, "versionId")?;
            }
        }
        let account_id = self.authorize(
            "BrowseMaterials",
            "read",
            AccessTarget {
                source_id: Some(&source_id),
                object_id: Some(&source_id),
                ..Default::default()
            },
        )?;
        // 来源状态、当前指针与比较用的两个版本取自同一只读快照。
        let tx = self.db.unchecked_transaction().map_err(db_err)?;
        let source =
            fetch_source(&tx, &source_id)?.ok_or_else(|| Failure::Missing("来源不存在".into()))?;
        require_source_owner(&tx, &source.id, &self.actor, &account_id)?;
        let ids: Vec<&str> = req
            .version_ids
            .iter()
            .flatten()
            .map(|id| id.trim())
            .collect();
        let materials = resolve_materials(
            &tx,
            &source.id,
            req.material_id.as_deref().map(str::trim),
            &ids,
        )?;
        let mut entries = Vec::new();
        for material in materials {
            entries.push(entry(&tx, material, &ids)?);
        }
        let mut missing = Vec::new();
        let mut texts = Vec::new();
        for &id in &ids {
            let Some(entry) = entries
                .first_mut()
                .filter(|e| e.versions.iter().any(|v| v.id == id))
            else {
                // 未知版本保持原来的裸标识。仅已核实归属的版本可以说明未留存原因。
                if !missing.iter().any(|m| m == id) {
                    missing.push(id.to_owned());
                }
                continue;
            };
            match local_text(&tx, &source.state, &entry.material.id, id)? {
                Ok(text) => texts.push(text),
                Err(reason) => {
                    if source.state == STATE_AVAILABLE
                        && entry.material.version_id.as_deref() == Some(id)
                    {
                        entry.retained = false;
                    }
                    let description = format!("{id}：{reason}");
                    if !missing.contains(&description) {
                        missing.push(description);
                    }
                }
            }
        }
        tx.commit().map_err(db_err)?;
        let diff = match texts.as_slice() {
            [from, to] => {
                let (added, removed, equal) = diff_counts(from, to);
                Some(ContentDiff {
                    from_version_id: ids[0].to_owned(),
                    to_version_id: ids[1].to_owned(),
                    added,
                    removed,
                    equal,
                })
            }
            _ => None,
        };
        Ok(BrowseView {
            source,
            materials: entries,
            diff,
            missing,
        })
    }
}

// 先验证全部版本的归属，只给版本时也无需列出整个来源。
fn resolve_materials(
    db: &Connection,
    source_id: &str,
    material_id: Option<&str>,
    ids: &[&str],
) -> PortResult<Vec<Material>> {
    let mut selected = None;
    if let Some(mid) = material_id {
        let Some(material) = fetch_material(db, mid)? else {
            return missing("材料不存在");
        };
        if material.source_id != source_id {
            return missing("材料不属于该来源");
        }
        selected = Some(material);
    }
    for id in ids {
        let Some(version) = fetch_version(db, id)? else {
            continue;
        };
        let owner = fetch_material(db, &version.material_id)?.ok_or(Failure::Denied)?;
        if owner.source_id != source_id {
            return Err(Failure::Denied);
        }
        if selected.as_ref().is_some_and(|m| m.id != owner.id) {
            return invalid("指定版本不属于同一材料");
        }
        selected = Some(owner);
    }
    if material_id.is_some() || !ids.is_empty() {
        return Ok(selected.into_iter().collect());
    }
    let mut stmt = db
        .prepare(
            "SELECT id,source_id,object_id,revision,version_id FROM files_materials
         WHERE source_id=?1 ORDER BY id",
        )
        .map_err(db_err)?;
    let rows = stmt
        .query_map([source_id], |r| {
            Ok(Material {
                id: r.get(0)?,
                source_id: r.get(1)?,
                object_id: r.get(2)?,
                revision: r.get(3)?,
                version_id: r.get(4)?,
            })
        })
        .map_err(db_err)?;
    rows.collect::<Result<_, _>>().map_err(db_err)
}

fn entry(db: &Connection, material: Material, ids: &[&str]) -> PortResult<BrowseEntry> {
    let mut stmt = db.prepare(
        "SELECT id,material_id,content_id,location_id,repository_id,commit_id,relative_id,observed_at
         FROM files_versions WHERE material_id=?1 AND (?2 IS NULL OR id IN (?2,?3)) ORDER BY seq,id",
    ).map_err(db_err)?;
    let rows = stmt
        .query_map(params![material.id, ids.first(), ids.get(1)], |r| {
            Ok(MaterialVersion {
                id: r.get(0)?,
                material_id: r.get(1)?,
                content_id: r.get(2)?,
                location_id: r.get(3)?,
                repository_id: r.get(4)?,
                commit_id: r.get(5)?,
                relative_id: r.get(6)?,
                observed_at: r.get(7)?,
            })
        })
        .map_err(db_err)?;
    let versions = rows.collect::<Result<_, _>>().map_err(db_err)?;
    // retained 始终指材料当前版，不把旧版缺失套给新版。
    let retained = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM files_versions WHERE id=?1 AND material_id=?2
         AND kind=?3 AND typeof(content)='text' AND octet_length(content)<=?4)",
            params![
                material.version_id,
                material.id,
                KIND_TEXT,
                MAX_TEXT_BYTES as i64
            ],
            |r| r.get(0),
        )
        .map_err(db_err)?;
    Ok(BrowseEntry {
        material,
        versions,
        retained,
    })
}

// 旧库可能已有超限、非文本或损坏的内容。只在范围和类型均核实后复制正文。
fn local_text(
    db: &Connection,
    state: &str,
    material_id: &str,
    id: &str,
) -> PortResult<Result<String, &'static str>> {
    match state {
        STATE_REVOKED => return Ok(Err("来源已撤回")),
        STATE_AVAILABLE => {}
        _ => return Ok(Err("来源不可用")),
    }
    db.query_row(
        "SELECT kind, octet_length(content),
            CASE WHEN kind=?3 AND typeof(content)='text' AND octet_length(content)<=?4
            THEN content END
         FROM files_versions WHERE id=?1 AND material_id=?2",
        params![id, material_id, KIND_TEXT, MAX_TEXT_BYTES as i64],
        |r| {
            let size: Option<i64> = r.get(1)?;
            Ok(match r.get::<_, String>(0)?.as_str() {
                KIND_BINARY => Err("二进制材料无文本正文"),
                OVER_LIMIT => Err("正文超限"),
                KIND_TEXT if size.is_none() => Err("正文未留存"),
                KIND_TEXT if size.is_some_and(|n| n > MAX_TEXT_BYTES as i64) => Err("正文超限"),
                KIND_TEXT => r
                    .get_ref(2)?
                    .as_str()
                    .map(str::to_owned)
                    .map_err(|_| "正文不可读"),
                _ => Err("正文不可读"),
            })
        },
    )
    .optional()
    .map_err(db_err)?
    .ok_or(Failure::Denied)
}
