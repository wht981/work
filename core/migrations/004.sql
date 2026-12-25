-- 004.sql: unified DDL for the eight public API domains (issues #66-#73, integrated in #74).
-- Executed by storage.rs inside one Immediate transaction. Pure SQL only (no module init calls),
-- IF NOT EXISTS kept for compatibility with module-level lazy init; column order is frozen because
-- positional INSERT statements depend on it. Legacy 002.sql projects/tasks stay for handoff v1 read-only use.

-- == chat (19 tables) ==
CREATE TABLE IF NOT EXISTS chat_chats(
  id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL,
  title TEXT NOT NULL,
  state TEXT NOT NULL,
  target_revision INTEGER NOT NULL,
  target_id TEXT,
  location_id TEXT,
  source_chat_id TEXT,
  cutoff_message_id TEXT,
  cutoff_revision INTEGER,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_targets(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  route_id TEXT NOT NULL,
  options_id TEXT,
  bot_id TEXT,
  bot_config_version INTEGER,
  location_id TEXT
);
CREATE TABLE IF NOT EXISTS chat_messages(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  sequence INTEGER NOT NULL,
  source TEXT NOT NULL,
  author_id TEXT,
  source_run_id TEXT,
  source_ref TEXT,
  text TEXT,
  reference_ids TEXT NOT NULL,
  target_id TEXT,
  route_id TEXT,
  created_at TEXT NOT NULL,
  UNIQUE(chat_id, sequence)
);
CREATE TABLE IF NOT EXISTS chat_corrections(
  message_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  target_id TEXT NOT NULL,
  request_id TEXT NOT NULL,
  PRIMARY KEY(message_id, revision)
);
CREATE TABLE IF NOT EXISTS chat_drafts(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL UNIQUE,
  revision INTEGER NOT NULL,
  text TEXT NOT NULL,
  reference_ids TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_checkpoints(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  draft_id TEXT NOT NULL,
  draft_revision INTEGER NOT NULL,
  anchor INTEGER NOT NULL,
  focus INTEGER NOT NULL,
  scroll_top REAL NOT NULL,
  focus_area TEXT NOT NULL,
  material_id TEXT,
  material_version_id TEXT,
  position_id TEXT,
  text TEXT NOT NULL,
  reference_ids TEXT NOT NULL,
  saved_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_selection(
  chat_id TEXT PRIMARY KEY,
  selection INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_catalog(
  chat_id TEXT NOT NULL,
  selection INTEGER NOT NULL,
  route_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  revision INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  complete INTEGER NOT NULL,
  model_ids TEXT NOT NULL,
  PRIMARY KEY(chat_id, selection)
);
CREATE TABLE IF NOT EXISTS chat_requests(
  request_id TEXT PRIMARY KEY,
  principal TEXT NOT NULL,
  action TEXT NOT NULL,
  input TEXT NOT NULL,
  result TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_events(
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  event_id TEXT NOT NULL,
  kind TEXT NOT NULL,
  chat_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  detail TEXT,
  message_id TEXT,
  checkpoint_id TEXT,
  draft_id TEXT,
  draft_revision INTEGER
);
CREATE TABLE IF NOT EXISTS chat_fork_refs(
  chat_id TEXT NOT NULL,
  seq INTEGER NOT NULL,
  reference_id TEXT NOT NULL,
  PRIMARY KEY(chat_id, seq)
);
CREATE TABLE IF NOT EXISTS chat_cursors(
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  position TEXT NOT NULL,
  expires_at INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_attempts(
  request_id TEXT PRIMARY KEY,
  principal TEXT NOT NULL,
  message_id TEXT NOT NULL,
  chat_id TEXT NOT NULL,
  route_id TEXT NOT NULL,
  selection INTEGER NOT NULL,
  generation INTEGER NOT NULL,
  thread TEXT NOT NULL,
  frozen TEXT NOT NULL,
  state TEXT NOT NULL,
  revision INTEGER NOT NULL,
  writer INTEGER NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_receipts(
  source_id TEXT NOT NULL,
  evidence_id TEXT NOT NULL,
  request_id TEXT NOT NULL,
  kind TEXT NOT NULL,
  revision INTEGER NOT NULL,
  PRIMARY KEY(source_id, evidence_id)
);
CREATE TABLE IF NOT EXISTS chat_queries(
  query_id TEXT PRIMARY KEY,
  request_id TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_impacts(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  digest TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_inbound_conflicts(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  chat_id TEXT NOT NULL,
  source_ref TEXT NOT NULL,
  existing_message_id TEXT NOT NULL,
  request_id TEXT NOT NULL,
  detail TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_tombstones(
  id TEXT PRIMARY KEY,
  deleted_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS chat_ids(name TEXT PRIMARY KEY, value INTEGER NOT NULL);

-- == project (12 tables) ==
CREATE TABLE IF NOT EXISTS project_meta(
    kind TEXT PRIMARY KEY,
    value INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS project_requests(
    actor TEXT NOT NULL,
    request_id TEXT NOT NULL,
    action TEXT NOT NULL,
    frozen TEXT NOT NULL,
    result TEXT NOT NULL,
    PRIMARY KEY(actor, request_id)
);
CREATE TABLE IF NOT EXISTS project_projects(
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    revision INTEGER NOT NULL,
    archived INTEGER NOT NULL DEFAULT 0,
    removed INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS project_links(
    project_id TEXT NOT NULL,
    target_kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    linked INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    PRIMARY KEY(project_id, target_kind, target_id)
);
CREATE TABLE IF NOT EXISTS project_goals(
    id TEXT PRIMARY KEY,
    outcome TEXT NOT NULL,
    revision INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS project_tasks(
    id TEXT PRIMARY KEY,
    title TEXT NOT NULL,
    revision INTEGER NOT NULL,
    phase TEXT NOT NULL,
    criteria TEXT NOT NULL,
    review_required INTEGER NOT NULL,
    paused INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0,
    returned INTEGER NOT NULL DEFAULT 0,
    parent_id TEXT,
    delivery_id TEXT,
    delivery_revision INTEGER,
    decision_id TEXT,
    version TEXT,
    reason TEXT,
    removed INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS project_task_goals(
    task_id TEXT NOT NULL,
    goal_id TEXT NOT NULL,
    PRIMARY KEY(task_id, goal_id)
);
CREATE TABLE IF NOT EXISTS project_task_dependencies(
    task_id TEXT NOT NULL,
    prerequisite_id TEXT NOT NULL,
    scope TEXT NOT NULL,
    linked INTEGER NOT NULL,
    condition TEXT,
    revision INTEGER NOT NULL,
    PRIMARY KEY(task_id, prerequisite_id, scope)
);
CREATE TABLE IF NOT EXISTS project_task_links(
    task_id TEXT NOT NULL,
    target_kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    mark TEXT,
    revision INTEGER NOT NULL,
    PRIMARY KEY(task_id, target_kind, target_id)
);
CREATE TABLE IF NOT EXISTS project_task_link_history(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    task_id TEXT NOT NULL,
    target_kind TEXT NOT NULL,
    target_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    linked INTEGER NOT NULL,
    mark TEXT,
    actor_id TEXT NOT NULL,
    at TEXT NOT NULL,
    change_id TEXT NOT NULL,
    event_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS project_events(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL,
    object_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    payload TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS project_previews(
    preview_id TEXT PRIMARY KEY,
    object_kind TEXT NOT NULL,
    object_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    snapshot TEXT NOT NULL,
    expires_at INTEGER NOT NULL
);

-- == materials (17 tables) ==
CREATE TABLE IF NOT EXISTS files_meta(
    kind TEXT PRIMARY KEY,
    value INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS files_requests(
    request_id TEXT PRIMARY KEY,
    actor TEXT NOT NULL,
    account_id TEXT NOT NULL,
    action TEXT NOT NULL,
    frozen TEXT NOT NULL,
    result TEXT NOT NULL
);
-- F3 适配（contracts gaps files-request-id）：InspectLocation、ReadMaterial、
-- InspectGit 是 external_read 却无 requestId。调用方传入的去重标识登记在
-- 本台账，先于任何外部端口调用持久化；result 为空表示已登记但从未完成
-- （崩溃或中断），重放按未知处理，需新标识主动核对。external 记录是否发生
-- 过真实外部读取（拒绝路径严格为 0）。
CREATE TABLE IF NOT EXISTS files_lookups(
    request_key TEXT PRIMARY KEY,
    actor TEXT NOT NULL,
    account_id TEXT NOT NULL,
    action TEXT NOT NULL,
    frozen TEXT NOT NULL,
    result TEXT,
    external INTEGER NOT NULL DEFAULT 0,
    source_id TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS files_sources(
    id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL,
    origin_id TEXT NOT NULL,
    account_id TEXT NOT NULL,
    root_id TEXT NOT NULL,
    host_id TEXT,
    state TEXT NOT NULL,
    checked_at TEXT NOT NULL,
    owner_actor TEXT NOT NULL,
    owner_account TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files_materials(
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL,
    object_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    version_id TEXT,
    seq INTEGER NOT NULL,
    UNIQUE(source_id, object_id)
);
-- 版本不可变；同号异内容隔离而不是覆盖。content 为 NULL 表示未留存
-- （二进制或撤回后清除的派生缓存），content_id 仍作为出处保留。
CREATE TABLE IF NOT EXISTS files_versions(
    id TEXT PRIMARY KEY,
    material_id TEXT NOT NULL,
    seq INTEGER NOT NULL,
    content_id TEXT NOT NULL,
    kind TEXT NOT NULL,
    content TEXT,
    location_id TEXT,
    repository_id TEXT,
    commit_id TEXT,
    relative_id TEXT,
    observed_at TEXT NOT NULL,
    UNIQUE(material_id, id)
);
CREATE TABLE IF NOT EXISTS files_references(
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL,
    material_id TEXT NOT NULL,
    version_id TEXT NOT NULL,
    start INTEGER,
    end INTEGER,
    direction TEXT NOT NULL,
    revision INTEGER NOT NULL,
    state TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files_locations(
    id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL,
    source_id TEXT NOT NULL,
    source_revision INTEGER NOT NULL,
    host_id TEXT NOT NULL,
    root_id TEXT NOT NULL,
    directory_id TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    project_id TEXT,
    project_revision INTEGER,
    repository_id TEXT,
    worktree_id TEXT,
    worktree_revision INTEGER,
    state TEXT NOT NULL,
    checked_at TEXT NOT NULL,
    UNIQUE(source_id, directory_id)
);
CREATE TABLE IF NOT EXISTS files_repositories(
    id TEXT PRIMARY KEY,
    host_id TEXT NOT NULL,
    root_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    owner_actor TEXT NOT NULL,
    owner_account TEXT NOT NULL,
    source_id TEXT NOT NULL DEFAULT ''
);
CREATE TABLE IF NOT EXISTS files_repository_sources(
    repo_id TEXT NOT NULL,
    source_id TEXT NOT NULL,
    PRIMARY KEY(repo_id, source_id)
);
CREATE TABLE IF NOT EXISTS files_worktrees(
    id TEXT PRIMARY KEY,
    repository_id TEXT NOT NULL,
    directory_id TEXT NOT NULL,
    registration_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    "primary" INTEGER NOT NULL,
    manager TEXT NOT NULL,
    harness_id TEXT,
    creation_run_id TEXT,
    branch_id TEXT,
    head_id TEXT,
    content_id TEXT NOT NULL,
    risks TEXT NOT NULL,
    unknown TEXT NOT NULL DEFAULT '[]',
    checked_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files_branches(
    id TEXT PRIMARY KEY,
    repository_id TEXT NOT NULL,
    name TEXT NOT NULL,
    tip_id TEXT,
    revision INTEGER NOT NULL,
    UNIQUE(repository_id, name)
);
CREATE TABLE IF NOT EXISTS files_commits(
    id TEXT PRIMARY KEY,
    repository_id TEXT NOT NULL,
    object_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files_plans(
    id TEXT PRIMARY KEY,
    revision INTEGER NOT NULL,
    operation TEXT NOT NULL,
    repository_id TEXT NOT NULL,
    repository_revision INTEGER NOT NULL,
    target_id TEXT NOT NULL,
    scope_id TEXT NOT NULL,
    worktree_id TEXT,
    worktree_revision INTEGER,
    branch_id TEXT,
    base_id TEXT,
    remote_id TEXT,
    risks TEXT NOT NULL,
    expires_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files_runs(
    id TEXT PRIMARY KEY,
    plan_id TEXT NOT NULL,
    approval_id TEXT NOT NULL,
    request_id TEXT NOT NULL DEFAULT '',
    actor TEXT NOT NULL DEFAULT '',
    account_id TEXT NOT NULL DEFAULT '',
    run_id TEXT,
    state TEXT NOT NULL,
    receipt TEXT,
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files_disclosures(
    id TEXT PRIMARY KEY,
    reference_id TEXT NOT NULL,
    reference_revision INTEGER NOT NULL,
    destination_id TEXT NOT NULL,
    purpose_id TEXT NOT NULL,
    run_id TEXT,
    state TEXT NOT NULL,
    receipt TEXT,
    at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files_events(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id TEXT NOT NULL UNIQUE,
    kind TEXT NOT NULL,
    object_id TEXT NOT NULL,
    revision INTEGER NOT NULL,
    payload TEXT NOT NULL
);

-- == harness (12 tables) ==
CREATE TABLE IF NOT EXISTS harness_meta(
  key TEXT PRIMARY KEY,
  value INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_env(
  id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL,
  display_name TEXT NOT NULL,
  source_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL,
  client_version TEXT NOT NULL,
  protocol_version TEXT NOT NULL,
  generation INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_scope(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  harness_id TEXT NOT NULL,
  selection INTEGER NOT NULL,
  generation INTEGER NOT NULL,
  location_id TEXT,
  facts TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_caps(
  id TEXT PRIMARY KEY,
  harness_id TEXT NOT NULL,
  scope_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  selection INTEGER NOT NULL,
  generation INTEGER NOT NULL,
  observed_at TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  complete INTEGER NOT NULL,
  missing TEXT,
  model_ids TEXT NOT NULL,
  actions TEXT NOT NULL,
  evidence_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_session(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  harness_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  state TEXT NOT NULL,
  source_session_id TEXT,
  cutoff_id TEXT,
  native_key TEXT UNIQUE
);
CREATE TABLE IF NOT EXISTS harness_intent(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  harness_id TEXT NOT NULL,
  mode TEXT NOT NULL,
  source_session_id TEXT,
  cutoff_id TEXT,
  scope_id TEXT NOT NULL,
  run_id TEXT,
  state TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_route(
  id TEXT PRIMARY KEY,
  chat_id TEXT NOT NULL,
  harness_id TEXT NOT NULL,
  mode TEXT NOT NULL,
  selection INTEGER NOT NULL,
  scope_id TEXT NOT NULL,
  capabilities_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  model_id TEXT,
  session_id TEXT,
  source_session_id TEXT,
  cutoff_id TEXT,
  material_ids TEXT NOT NULL,
  differences TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_read_grant(
  id TEXT PRIMARY KEY,
  source_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  revoked INTEGER NOT NULL,
  revision INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_read_log(
  request_id TEXT PRIMARY KEY,
  action TEXT NOT NULL,
  params TEXT NOT NULL,
  outcome TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_subscription(
  id TEXT PRIMARY KEY,
  request_id TEXT NOT NULL,
  session_id TEXT NOT NULL,
  scope_id TEXT NOT NULL,
  until TEXT NOT NULL,
  until_ms INTEGER NOT NULL,
  generation INTEGER NOT NULL,
  handle TEXT,
  state TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_writer(
  native_key TEXT PRIMARY KEY,
  request_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS harness_event(
  event_id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL,
  kind TEXT NOT NULL,
  payload TEXT NOT NULL
);

-- == delivery (11 tables) ==
CREATE TABLE IF NOT EXISTS dapi_meta (
  key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS dapi_requests (
  request_id TEXT PRIMARY KEY, action TEXT NOT NULL,
  body TEXT NOT NULL, result TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS dapi_artifacts (
  id TEXT PRIMARY KEY, current_version TEXT, revision INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS dapi_artifact_versions (
  id TEXT PRIMARY KEY, artifact_id TEXT NOT NULL, version TEXT NOT NULL,
  material_id TEXT, material_version_id TEXT,
  UNIQUE(artifact_id, version));
CREATE TABLE IF NOT EXISTS dapi_reports (
  id TEXT PRIMARY KEY, source_id TEXT NOT NULL, account_id TEXT NOT NULL,
  external_id TEXT NOT NULL, event_id TEXT NOT NULL,
  observed_at TEXT NOT NULL, recorded_at TEXT NOT NULL, text_ref TEXT,
  state TEXT NOT NULL, revision INTEGER NOT NULL,
  UNIQUE(source_id, account_id, external_id, event_id));
CREATE TABLE IF NOT EXISTS dapi_criterion_methods (
  target_id TEXT NOT NULL, criterion TEXT NOT NULL, method TEXT NOT NULL,
  PRIMARY KEY (target_id, criterion));
CREATE TABLE IF NOT EXISTS dapi_deliveries (
  id TEXT PRIMARY KEY, version TEXT NOT NULL, revision INTEGER NOT NULL,
  artifact_version_ids TEXT NOT NULL, report_ids TEXT NOT NULL,
  recipient_id TEXT NOT NULL, criteria TEXT NOT NULL, task_ids TEXT NOT NULL,
  run_id TEXT, receipt_id TEXT, supersedes_id TEXT, recorded_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS dapi_evidence (
  id TEXT PRIMARY KEY, report_id TEXT NOT NULL, delivery_id TEXT NOT NULL,
  target_id TEXT NOT NULL, version TEXT NOT NULL, criterion TEXT NOT NULL,
  method TEXT NOT NULL, finding TEXT NOT NULL,
  supersedes_id TEXT, revision INTEGER NOT NULL, recorded_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS dapi_points (
  id TEXT PRIMARY KEY, group_id TEXT NOT NULL, delivery_id TEXT NOT NULL,
  target_id TEXT NOT NULL, version TEXT NOT NULL, criterion TEXT NOT NULL,
  required_method TEXT, revision INTEGER NOT NULL, state TEXT NOT NULL,
  decision_id TEXT);
CREATE TABLE IF NOT EXISTS dapi_decisions (
  id TEXT PRIMARY KEY, point_id TEXT NOT NULL, delivery_id TEXT NOT NULL,
  target_id TEXT NOT NULL, version TEXT NOT NULL, criterion TEXT NOT NULL,
  actor_id TEXT NOT NULL, action TEXT NOT NULL, evidence_ids TEXT NOT NULL,
  reason TEXT NOT NULL, revision INTEGER NOT NULL, supersedes_id TEXT,
  recorded_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS dapi_events (
  event_id TEXT PRIMARY KEY, kind TEXT NOT NULL, payload TEXT NOT NULL,
  recorded_at TEXT NOT NULL);

-- == events (15 tables) ==
CREATE TABLE IF NOT EXISTS events_meta(
    key TEXT PRIMARY KEY,
    value INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS events_epochs(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL,
    generation INTEGER NOT NULL,
    at_epoch INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS events_queries(
    archive TEXT NOT NULL,
    query_id TEXT NOT NULL,
    principal TEXT NOT NULL,
    account TEXT NOT NULL,
    scope TEXT NOT NULL,
    purpose TEXT NOT NULL,
    spec TEXT NOT NULL,
    epoch INTEGER NOT NULL,
    rebuilt INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(archive, query_id)
);
CREATE TABLE IF NOT EXISTS events_query_snapshots(
    archive TEXT NOT NULL,
    query_id TEXT NOT NULL,
    row_id TEXT NOT NULL,
    fact TEXT NOT NULL,
    PRIMARY KEY(archive, query_id, row_id)
);
CREATE TABLE IF NOT EXISTS events_current(
    archive TEXT NOT NULL,
    row_id TEXT NOT NULL,
    fact TEXT NOT NULL,
    PRIMARY KEY(archive, row_id)
);
CREATE TABLE IF NOT EXISTS events_projection(
    archive TEXT NOT NULL,
    row_id TEXT NOT NULL,
    fact TEXT NOT NULL,
    PRIMARY KEY(archive, row_id)
);
CREATE TABLE IF NOT EXISTS events_seen(
    archive TEXT NOT NULL,
    source TEXT NOT NULL,
    account TEXT NOT NULL,
    event_id TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    seq INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(archive, source, account, event_id)
);
CREATE TABLE IF NOT EXISTS events_quarantine(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    archive TEXT NOT NULL,
    source TEXT NOT NULL,
    account TEXT NOT NULL,
    event_id TEXT NOT NULL,
    reason TEXT NOT NULL,
    fingerprint TEXT NOT NULL,
    record_seq INTEGER NOT NULL DEFAULT 0,
    UNIQUE(archive, source, account, event_id, reason, fingerprint)
);
CREATE TABLE IF NOT EXISTS events_txns(
    txn_seq INTEGER PRIMARY KEY AUTOINCREMENT,
    generation INTEGER NOT NULL,
    at_epoch INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS events_log(
    seq INTEGER PRIMARY KEY AUTOINCREMENT,
    txn_seq INTEGER NOT NULL,
    archive TEXT NOT NULL,
    row_id TEXT NOT NULL,
    old_fact TEXT,
    new_fact TEXT,
    revision INTEGER NOT NULL,
    source_kind TEXT NOT NULL,
    source_id TEXT NOT NULL,
    source_revision INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS events_log_archive_seq ON events_log(archive, seq);
CREATE TABLE IF NOT EXISTS events_cursors(
    id TEXT PRIMARY KEY,
    kind TEXT NOT NULL,
    archive TEXT NOT NULL,
    principal TEXT NOT NULL,
    account TEXT NOT NULL,
    scope TEXT NOT NULL,
    purpose TEXT NOT NULL,
    entry TEXT NOT NULL,
    query_id TEXT NOT NULL,
    spec TEXT NOT NULL,
    auth_revision INTEGER NOT NULL,
    generation INTEGER NOT NULL,
    query_epoch INTEGER NOT NULL,
    position INTEGER NOT NULL,
    offset INTEGER NOT NULL DEFAULT 0,
    snapshot_json TEXT,
    as_of TEXT NOT NULL,
    expires_epoch INTEGER NOT NULL,
    expires_at TEXT NOT NULL,
    owner_subscription TEXT
);
CREATE TABLE IF NOT EXISTS events_subscriptions(
    id TEXT PRIMARY KEY,
    archive TEXT NOT NULL,
    principal TEXT NOT NULL,
    account TEXT NOT NULL,
    scope TEXT NOT NULL,
    purpose TEXT NOT NULL,
    entry TEXT NOT NULL,
    query_id TEXT NOT NULL,
    spec TEXT NOT NULL,
    auth_revision INTEGER NOT NULL,
    generation INTEGER NOT NULL,
    query_epoch INTEGER NOT NULL,
    state TEXT NOT NULL,
    expires_epoch INTEGER NOT NULL,
    expires_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS events_subscription_progress(
    subscription_id TEXT NOT NULL,
    cursor_id TEXT NOT NULL,
    position INTEGER NOT NULL,
    PRIMARY KEY(subscription_id, cursor_id)
);
CREATE TABLE IF NOT EXISTS events_requests(
    principal TEXT NOT NULL,
    request_id TEXT NOT NULL,
    frozen TEXT NOT NULL,
    subscription_id TEXT NOT NULL,
    PRIMARY KEY(principal, request_id)
);
CREATE TABLE IF NOT EXISTS events_batches(
    subscription_id TEXT NOT NULL,
    from_cursor_id TEXT NOT NULL,
    next_cursor_id TEXT NOT NULL,
    batch_json TEXT NOT NULL,
    PRIMARY KEY(subscription_id, from_cursor_id)
);

-- == dispatch (17 tables) ==
CREATE TABLE IF NOT EXISTS dispatch_meta(
  key TEXT PRIMARY KEY,
  value INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_scope(
  id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL,
  actor_id TEXT NOT NULL,
  origin_id TEXT NOT NULL,
  action TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL,
  target_id TEXT NOT NULL,
  target_version TEXT NOT NULL,
  content_ref TEXT NOT NULL,
  route_ref TEXT NOT NULL,
  capability_revision INTEGER NOT NULL,
  limits_ref TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  source_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  approval_state TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_grant(
  id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL,
  scope_id TEXT NOT NULL,
  scope_revision INTEGER NOT NULL,
  authority_id TEXT NOT NULL,
  permission TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  revoked INTEGER NOT NULL,
  spent_by TEXT
);
CREATE TABLE IF NOT EXISTS dispatch_run(
  id TEXT PRIMARY KEY,
  request_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  state TEXT NOT NULL,
  actor_id TEXT NOT NULL,
  scope_id TEXT NOT NULL,
  grant_id TEXT NOT NULL,
  target_version TEXT NOT NULL,
  origin_id TEXT NOT NULL,
  message_id TEXT,
  chat_id TEXT,
  session_id TEXT,
  harness_id TEXT,
  bot_id TEXT,
  parent_run_id TEXT,
  retry_of TEXT,
  delivery_ids TEXT,
  native_run_id TEXT,
  checked_at TEXT,
  source_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL,
  route_ref TEXT NOT NULL,
  generation INTEGER NOT NULL,
  action TEXT NOT NULL,
  created_at TEXT NOT NULL,
  writer_held INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS dispatch_one_writer
  ON dispatch_run(source_id, account_id, profile_id, route_ref)
  WHERE writer_held=1;
CREATE TABLE IF NOT EXISTS dispatch_receipt(
  id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL,
  source_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL,
  native_object TEXT NOT NULL,
  event_id TEXT NOT NULL,
  target_version TEXT NOT NULL,
  kind TEXT NOT NULL,
  evidence_id TEXT NOT NULL,
  observed_at TEXT NOT NULL,
  native_run_id TEXT,
  run_revision INTEGER NOT NULL,
  UNIQUE(source_id, account_id, profile_id, native_object, event_id)
);
CREATE TABLE IF NOT EXISTS dispatch_approval(
  id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  route_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  item_id TEXT NOT NULL,
  native_approval_id TEXT NOT NULL,
  scope_id TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  state TEXT NOT NULL,
  decision TEXT,
  UNIQUE(run_id, route_id, generation, item_id, native_approval_id)
);
CREATE TABLE IF NOT EXISTS dispatch_stop(
  id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL,
  route_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  revision INTEGER NOT NULL,
  state TEXT NOT NULL,
  effects_ref TEXT
);
CREATE TABLE IF NOT EXISTS dispatch_tool_return(
  id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL,
  call_id TEXT NOT NULL UNIQUE,
  review_run_id TEXT NOT NULL,
  delivery_id TEXT NOT NULL,
  version TEXT NOT NULL,
  route_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  revision INTEGER NOT NULL,
  state TEXT NOT NULL,
  source_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_request(
  request_id TEXT PRIMARY KEY,
  action TEXT NOT NULL,
  source_id TEXT NOT NULL,
  actor_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL,
  params TEXT NOT NULL,
  outcome TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_read_grant(
  id TEXT PRIMARY KEY,
  source_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  revoked INTEGER NOT NULL,
  revision INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_generation(
  route_ref TEXT PRIMARY KEY,
  generation INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_target(
  target_id TEXT PRIMARY KEY,
  current_version TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_scope_limit(
  scope_id TEXT PRIMARY KEY,
  remaining INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_budget_pool(
  pool_id TEXT PRIMARY KEY,
  remaining INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_scope_pool(
  scope_id TEXT PRIMARY KEY,
  pool_id TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_waiting_call(
  call_id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL,
  route_id TEXT NOT NULL,
  generation INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS dispatch_event(
  event_id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL,
  kind TEXT NOT NULL,
  payload TEXT NOT NULL
);

-- == coordination (18 tables) ==
CREATE TABLE IF NOT EXISTS coordination_meta(
  key TEXT PRIMARY KEY,
  value INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_team(
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  owner_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  updated_at TEXT NOT NULL,
  updated_ms INTEGER NOT NULL,
  updated_seq INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_bot(
  id TEXT PRIMARY KEY,
  owner_id TEXT NOT NULL,
  name TEXT NOT NULL,
  revision INTEGER NOT NULL,
  config_version INTEGER NOT NULL,
  state TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  updated_ms INTEGER NOT NULL,
  updated_seq INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_bot_config(
  bot_id TEXT NOT NULL,
  version INTEGER NOT NULL,
  duty TEXT NOT NULL,
  skill_refs TEXT NOT NULL,
  tools TEXT NOT NULL,
  harness_id TEXT,
  model_ref TEXT,
  created_at TEXT NOT NULL,
  PRIMARY KEY(bot_id, version)
);
CREATE TABLE IF NOT EXISTS coordination_participation(
  subject_kind TEXT NOT NULL,
  subject_id TEXT NOT NULL,
  container_kind TEXT NOT NULL,
  container_id TEXT NOT NULL,
  present INTEGER NOT NULL,
  revision INTEGER NOT NULL,
  updated_at TEXT NOT NULL,
  updated_ms INTEGER NOT NULL,
  updated_seq INTEGER NOT NULL,
  PRIMARY KEY(subject_kind, subject_id, container_kind, container_id)
);
CREATE INDEX IF NOT EXISTS coordination_part_container
  ON coordination_participation(container_kind, container_id);
CREATE TABLE IF NOT EXISTS coordination_memory(
  id TEXT PRIMARY KEY,
  bot_id TEXT NOT NULL,
  source_ref TEXT NOT NULL,
  scope_ref TEXT NOT NULL,
  content_ref TEXT,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  revision INTEGER NOT NULL,
  deleted INTEGER NOT NULL DEFAULT 0,
  source_revoked INTEGER NOT NULL DEFAULT 0,
  updated_at TEXT NOT NULL,
  updated_ms INTEGER NOT NULL,
  updated_seq INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS coordination_memory_bot ON coordination_memory(bot_id);
CREATE TABLE IF NOT EXISTS coordination_director(
  user_id TEXT NOT NULL,
  scope_ref TEXT NOT NULL,
  bot_id TEXT,
  revision INTEGER NOT NULL,
  expires_at TEXT,
  expires_at_ms INTEGER,
  updated_at TEXT NOT NULL,
  updated_ms INTEGER NOT NULL,
  updated_seq INTEGER NOT NULL,
  PRIMARY KEY(user_id, scope_ref)
);
CREATE INDEX IF NOT EXISTS coordination_director_bot ON coordination_director(bot_id);
CREATE TABLE IF NOT EXISTS coordination_proposal(
  id TEXT PRIMARY KEY,
  revision INTEGER NOT NULL,
  user_id TEXT NOT NULL,
  scope_ref TEXT NOT NULL,
  origin_ref TEXT NOT NULL,
  origin_kind TEXT NOT NULL,
  bot_id TEXT,
  config_version INTEGER,
  director_revision INTEGER,
  chat_id TEXT,
  task_id TEXT,
  reason TEXT NOT NULL,
  impact TEXT NOT NULL,
  uncertainty TEXT,
  evidence_refs TEXT NOT NULL,
  step_ids TEXT NOT NULL,
  as_of TEXT NOT NULL,
  as_of_ms INTEGER NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  state TEXT NOT NULL,
  updated_at TEXT NOT NULL,
  updated_ms INTEGER NOT NULL,
  updated_seq INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS coordination_prop_scope ON coordination_proposal(scope_ref, state);
CREATE TABLE IF NOT EXISTS coordination_step(
  id TEXT PRIMARY KEY,
  proposal_id TEXT NOT NULL,
  purpose TEXT NOT NULL,
  target_ref TEXT NOT NULL,
  input_refs TEXT NOT NULL,
  after_refs TEXT NOT NULL,
  return_scope_ref TEXT NOT NULL,
  limit_ref TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  pos INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS coordination_step_prop ON coordination_step(proposal_id, pos);
CREATE TABLE IF NOT EXISTS coordination_invitation(
  proposal_id TEXT NOT NULL,
  user_id TEXT NOT NULL,
  revision INTEGER NOT NULL,
  not_before TEXT NOT NULL,
  not_before_ms INTEGER NOT NULL,
  muted INTEGER NOT NULL,
  last_prompt_proposal_revision INTEGER NOT NULL DEFAULT 0,
  updated_at TEXT NOT NULL,
  updated_ms INTEGER NOT NULL,
  updated_seq INTEGER NOT NULL,
  PRIMARY KEY(proposal_id, user_id)
);
CREATE TABLE IF NOT EXISTS coordination_impact_preview(
  impact_ref TEXT PRIMARY KEY,
  kind TEXT NOT NULL,
  bot_id TEXT,
  container_kind TEXT,
  container_id TEXT,
  revision INTEGER NOT NULL,
  fingerprint TEXT NOT NULL,
  expires_at TEXT NOT NULL,
  expires_at_ms INTEGER NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_request(
  request_id TEXT PRIMARY KEY,
  action TEXT NOT NULL,
  principal_key TEXT NOT NULL,
  params TEXT NOT NULL,
  result_json TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_event(
  seq INTEGER PRIMARY KEY AUTOINCREMENT,
  event_id TEXT NOT NULL UNIQUE,
  kind TEXT NOT NULL,
  payload TEXT NOT NULL,
  created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_return(
  step_id TEXT PRIMARY KEY,
  return_id TEXT NOT NULL UNIQUE,
  proposal_id TEXT NOT NULL,
  run_id TEXT NOT NULL,
  call_id TEXT NOT NULL,
  review_run_id TEXT NOT NULL,
  delivery_id TEXT NOT NULL,
  version TEXT NOT NULL,
  state TEXT NOT NULL,
  revision INTEGER NOT NULL,
  UNIQUE(run_id, call_id)
);
CREATE TABLE IF NOT EXISTS coordination_step_run(
  child_run_id TEXT PRIMARY KEY,
  proposal_id TEXT NOT NULL,
  step_id TEXT NOT NULL,
  parent_run_id TEXT,
  linked_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_memory_cache(
  memory_id TEXT PRIMARY KEY,
  content_ref TEXT NOT NULL,
  derived_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_page_cursor(
  token TEXT PRIMARY KEY,
  view TEXT NOT NULL,
  scope_ref TEXT NOT NULL,
  target_ref TEXT,
  watermark_seq INTEGER NOT NULL,
  last_ms INTEGER NOT NULL,
  last_key TEXT NOT NULL,
  expires_ms INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS coordination_followup(
  trigger_ref TEXT PRIMARY KEY,
  delivery_id TEXT NOT NULL,
  version TEXT NOT NULL,
  proposal_id TEXT NOT NULL
);

-- == compose integration bindings (owned by core compose layer, #74) ==
CREATE TABLE IF NOT EXISTS compose_grant_binding(
  grant_id TEXT PRIMARY KEY,
  scope_id TEXT NOT NULL,
  harness_id TEXT NOT NULL,
  model_id TEXT NOT NULL DEFAULT '',
  generation INTEGER NOT NULL,
  source_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  profile_id TEXT NOT NULL,
  UNIQUE(harness_id, model_id, generation, scope_id)
);
CREATE TABLE IF NOT EXISTS compose_key_reservation(
  harness_id TEXT NOT NULL,
  model_id TEXT NOT NULL DEFAULT '',
  generation INTEGER NOT NULL,
  grant_id TEXT NOT NULL,
  scope_id TEXT NOT NULL,
  PRIMARY KEY(harness_id, model_id, generation)
);
CREATE TABLE IF NOT EXISTS compose_attempt_link(
  chat_request_id TEXT PRIMARY KEY,
  run_id TEXT NOT NULL UNIQUE,
  grant_id TEXT NOT NULL,
  scope_id TEXT NOT NULL,
  dispatch_request_id TEXT NOT NULL
);

PRAGMA user_version=4;
