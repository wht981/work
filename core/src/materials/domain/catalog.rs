//! 按稳定标识读取本地材料、版本、引用与位置。对象授权由动作在读取流程中核对。
use super::db_err;
use crate::materials::{Failure, PortResult, STATE_VERIFIED};
use handoff::api::files::{Material, MaterialVersion, Reference, Source, WorkLocation};
use rusqlite::{params, Connection, OptionalExtension};

pub(super) fn fetch_source(db: &Connection, id: &str) -> PortResult<Option<Source>> {
    db.query_row(
        "SELECT id,revision,origin_id,account_id,root_id,host_id,state,checked_at
         FROM files_sources WHERE id=?1",
        [id],
        |r| {
            Ok(Source {
                id: r.get(0)?,
                revision: r.get(1)?,
                origin_id: r.get(2)?,
                account_id: r.get(3)?,
                root_id: r.get(4)?,
                host_id: r.get(5)?,
                state: r.get(6)?,
                checked_at: r.get(7)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

pub(super) fn fetch_material(db: &Connection, id: &str) -> PortResult<Option<Material>> {
    db.query_row(
        "SELECT id,source_id,object_id,revision,version_id FROM files_materials WHERE id=?1",
        [id],
        |r| {
            Ok(Material {
                id: r.get(0)?,
                source_id: r.get(1)?,
                object_id: r.get(2)?,
                revision: r.get(3)?,
                version_id: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

pub(super) fn fetch_material_by_object(
    db: &Connection,
    source_id: &str,
    object_id: &str,
) -> PortResult<Option<Material>> {
    db.query_row(
        "SELECT id,source_id,object_id,revision,version_id FROM files_materials
         WHERE source_id=?1 AND object_id=?2",
        params![source_id, object_id],
        |r| {
            Ok(Material {
                id: r.get(0)?,
                source_id: r.get(1)?,
                object_id: r.get(2)?,
                revision: r.get(3)?,
                version_id: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

pub(super) fn fetch_material_seq(db: &Connection, id: &str) -> PortResult<i64> {
    db.query_row("SELECT seq FROM files_materials WHERE id=?1", [id], |r| {
        r.get(0)
    })
    .map_err(db_err)
}

pub(super) fn fetch_version(db: &Connection, id: &str) -> PortResult<Option<MaterialVersion>> {
    db.query_row(
        "SELECT id,material_id,content_id,location_id,repository_id,commit_id,relative_id,observed_at
         FROM files_versions WHERE id=?1",
        [id],
        |r| {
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
        },
    )
    .optional()
    .map_err(db_err)
}

pub(super) struct VersionRow {
    pub(super) version: MaterialVersion,
    // 仍按原列型解码序号，损坏行不得当作有效版本。
    _seq: i64,
    pub(super) kind: String,
    pub(super) content: Option<String>,
}

pub(super) fn fetch_version_row(db: &Connection, id: &str) -> PortResult<Option<VersionRow>> {
    db.query_row(
        "SELECT id,material_id,content_id,location_id,repository_id,commit_id,relative_id,observed_at,
                seq,kind,content
         FROM files_versions WHERE id=?1",
        [id],
        |r| {
            Ok(VersionRow {
                version: MaterialVersion {
                    id: r.get(0)?,
                    material_id: r.get(1)?,
                    content_id: r.get(2)?,
                    location_id: r.get(3)?,
                    repository_id: r.get(4)?,
                    commit_id: r.get(5)?,
                    relative_id: r.get(6)?,
                    observed_at: r.get(7)?,
                },
                _seq: r.get(8)?,
                kind: r.get(9)?,
                content: r.get(10)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

pub(super) fn fetch_reference(
    db: &Connection,
    id: &str,
) -> PortResult<Option<(Reference, String)>> {
    db.query_row(
        "SELECT id,source_id,material_id,version_id,start,end,revision,state,direction
         FROM files_references WHERE id=?1",
        [id],
        |r| {
            Ok((
                Reference {
                    id: r.get(0)?,
                    source_id: r.get(1)?,
                    material_id: r.get(2)?,
                    version_id: r.get(3)?,
                    start: r.get(4)?,
                    end: r.get(5)?,
                    revision: r.get(6)?,
                    state: r.get(7)?,
                },
                r.get(8)?,
            ))
        },
    )
    .optional()
    .map_err(db_err)
}

pub(super) fn fetch_location(db: &Connection, id: &str) -> PortResult<Option<WorkLocation>> {
    db.query_row(
        "SELECT id,revision,source_id,source_revision,host_id,root_id,directory_id,scope_id,
                project_id,project_revision,repository_id,worktree_id,worktree_revision,
                checked_at,state
         FROM files_locations WHERE id=?1",
        [id],
        |r| {
            Ok(WorkLocation {
                id: r.get(0)?,
                revision: r.get(1)?,
                source_id: r.get(2)?,
                source_revision: r.get(3)?,
                host_id: r.get(4)?,
                root_id: r.get(5)?,
                directory_id: r.get(6)?,
                scope_id: r.get(7)?,
                project_id: r.get(8)?,
                project_revision: r.get(9)?,
                repository_id: r.get(10)?,
                worktree_id: r.get(11)?,
                worktree_revision: r.get(12)?,
                checked_at: r.get(13)?,
            })
        },
    )
    .optional()
    .map_err(db_err)
}

pub(super) fn require_verified_location(db: &Connection, id: &str) -> PortResult<()> {
    let state: Option<String> = db
        .query_row("SELECT state FROM files_locations WHERE id=?1", [id], |r| {
            r.get(0)
        })
        .optional()
        .map_err(db_err)?;
    if state.as_deref() != Some(STATE_VERIFIED) {
        return Err(Failure::Unavailable("位置未核实".into()));
    }
    Ok(())
}
