//! 仅在同一材料的已留存版本之间计算差异。
use super::access::{require_source_owner, AccessTarget};
use super::catalog::{fetch_material, fetch_source, fetch_version_row};
use super::{check_id, db_err};
use crate::materials::{
    invalid, missing, BrowseEntry, BrowseView, ContentDiff, Failure, MaterialsDomain, PortResult,
};
use handoff::api::files::{BrowseMaterials, Material, MaterialVersion};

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
        let source = fetch_source(self.db, &source_id)?;
        let Some(source) = source else {
            return missing("来源不存在");
        };
        require_source_owner(self.db, &source.id, &self.actor, &account_id)?;
        let mut materials: Vec<Material> = Vec::new();
        if let Some(mid) = &req.material_id {
            let material = fetch_material(self.db, mid.trim())?;
            let Some(material) = material else {
                return missing("材料不存在");
            };
            if material.source_id != source.id {
                return missing("材料不属于该来源");
            }
            materials.push(material);
        } else {
            let mut stmt = self
                .db
                .prepare(
                    "SELECT id,source_id,object_id,revision,version_id FROM files_materials
                     WHERE source_id=?1 ORDER BY id",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map([&source.id], |r| {
                    Ok(Material {
                        id: r.get(0)?,
                        source_id: r.get(1)?,
                        object_id: r.get(2)?,
                        revision: r.get(3)?,
                        version_id: r.get(4)?,
                    })
                })
                .map_err(db_err)?;
            for row in rows {
                materials.push(row.map_err(db_err)?);
            }
        }
        // 若只给版本，跳过不含这些版本的材料。
        if let Some(ids) = &req.version_ids {
            if req.material_id.is_none() {
                let mut owners: Vec<String> = Vec::new();
                for id in ids {
                    if let Some(row) = fetch_version_row(self.db, id.trim())? {
                        let owner_material = fetch_material(self.db, &row.version.material_id)?;
                        let Some(owner_material) = owner_material else {
                            return Err(Failure::Denied);
                        };
                        if owner_material.source_id != source.id {
                            return Err(Failure::Denied);
                        }
                        if !owners.contains(&row.version.material_id) {
                            owners.push(row.version.material_id);
                        }
                    }
                }
                if owners.len() > 1 {
                    return invalid("指定版本属于多个材料，请先给 materialId");
                }
                materials.retain(|m| owners.contains(&m.id));
            }
        }
        let mut missing_versions: Vec<String> = Vec::new();
        if let Some(ids) = &req.version_ids {
            for id in ids {
                let id = id.trim();
                match fetch_version_row(self.db, id)? {
                    None => {
                        if !missing_versions.contains(&id.to_string()) {
                            missing_versions.push(id.to_string());
                        }
                    }
                    Some(row) => {
                        // B5：版本必须属于请求来源（且若指定 material 则属于该材料），
                        // 跨来源/错属在计算差异前即拒绝，不泄露其他来源内容。
                        let owner_material = fetch_material(self.db, &row.version.material_id)?;
                        let Some(owner_material) = owner_material else {
                            return Err(Failure::Denied);
                        };
                        if owner_material.source_id != source.id {
                            return Err(Failure::Denied);
                        }
                        if let Some(mid) = &req.material_id {
                            if row.version.material_id != mid.trim() {
                                return invalid("指定版本不属于该材料");
                            }
                        }
                        if row.content.is_none() {
                            if !missing_versions.contains(&id.to_string()) {
                                missing_versions.push(id.to_string());
                            }
                        }
                    }
                }
            }
        }
        let mut entries: Vec<BrowseEntry> = Vec::new();
        for material in materials {
            let mut stmt = self
                .db
                .prepare(
                    "SELECT id,material_id,content_id,location_id,repository_id,commit_id,
                            relative_id,observed_at
                     FROM files_versions WHERE material_id=?1 ORDER BY seq,id",
                )
                .map_err(db_err)?;
            let rows = stmt
                .query_map([&material.id], |r| {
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
            let mut versions: Vec<MaterialVersion> = Vec::new();
            for row in rows {
                versions.push(row.map_err(db_err)?);
            }
            if let Some(ids) = &req.version_ids {
                let wanted: Vec<String> = ids.iter().map(|s| s.trim().to_string()).collect();
                versions.retain(|v| wanted.contains(&v.id));
            }
            let retained = material
                .version_id
                .as_deref()
                .map(|vid| {
                    fetch_version_row(self.db, vid)
                        .ok()
                        .flatten()
                        .map(|row| row.content.is_some())
                        .unwrap_or(false)
                })
                .unwrap_or(false);
            entries.push(BrowseEntry {
                material,
                versions,
                retained,
            });
        }
        let diff = match &req.version_ids {
            Some(ids) if ids.len() == 2 => {
                let first = fetch_version_row(self.db, ids[0].trim())?;
                let second = fetch_version_row(self.db, ids[1].trim())?;
                match (first, second) {
                    (Some(a), Some(b))
                        if a.version.material_id == b.version.material_id
                            && a.content.is_some() == b.content.is_some()
                            && a.content.is_some() =>
                    {
                        let (added, removed, equal) = diff_counts(
                            a.content.as_deref().unwrap_or(""),
                            b.content.as_deref().unwrap_or(""),
                        );
                        Some(ContentDiff {
                            from_version_id: a.version.id,
                            to_version_id: b.version.id,
                            added,
                            removed,
                            equal,
                        })
                    }
                    _ => None,
                }
            }
            _ => None,
        };
        Ok(BrowseView {
            source,
            materials: entries,
            diff,
            missing: missing_versions,
        })
    }
}
