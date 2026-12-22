// Generated from contracts/src/desktop.rs. Do not edit.
declare namespace WorkIPC {
  type Anchor = { direction: string; end: number; scroll: number; start: number }
  type Change = { decision?: Decision | null; expected: number; scene: Scene }
  type Decision = { action: string; event: string; reason: string; target: string; version: string }
  type FinishArgs = { quit: boolean }
  type Reading = { current_version: string; decision: Decision | null; paper: string; protocol: 1; report: Report; review: Review; revision: number; scene: Scene }
  type Report = { account: string; attempt: string | null; event: string; evidence: string; source: string; target: string; time: string; title: string; version: string }
  type Review = { all_returned: boolean; first: ReviewItem; history: Report | null; pending: boolean; queue_pending: boolean; second: ReviewItem }
  type ReviewItem = { can_defer: boolean; can_resume: boolean; can_return: boolean; current_version: string; decision: Decision | null; event: string; pending: boolean; stale: boolean; target: string; version: string }
  type SaveArgs = { change: Change }
  type Scene = { draft: string; focus: string; material: string; note: Anchor; paper: Anchor; version: string }
  type Selection = { event: string; expected: number }
  type Snapshot = { current_version: string; decision: Decision | null; report: Report; review: Review; revision: number; scene: Scene }
  interface DesktopErrors {
    finish: "sender" | "invalid" | "hide"
    read: "sender" | "invalid" | "unavailable" | "locked"
    save: "sender" | "invalid" | "conflict or invalid change" | "locked"
    select_report: "sender" | "invalid" | "stale selection" | "locked"
  }
  interface DesktopCommands {
    finish: [FinishArgs, void]
    read: [undefined, Reading]
    save: [SaveArgs, number]
    select_report: [Selection, Snapshot]
  }
}
