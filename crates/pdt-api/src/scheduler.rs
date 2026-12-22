//! Scheduling: the pickup watch that feeds auto-start's workflow ("Pick up tickets", PDT-327), the
//! host's cap on agents running a turn (slots for PDT's own work), and who owns a ticket's workflow step now (the
//! Board's cards).

use crate::routes::AppState;
use pdt_core::inbox::{InboxGroup, InboxKind};
use pdt_core::policy::{AutoStart, auto_start_at, settles_at};
use pdt_core::session::AgentKind;
use pdt_core::ticket::{TicketAgent, TicketAgentState, TicketQuery, TicketStage, TicketSummary};
use pdt_core::workflow::agent::AgentStepState;
use pdt_core::workflow::api::NewLogEvent;
use pdt_core::workflow::api::{Scope, StepStatus};
use pdt_core::workflow::events::{SLOT_FREED, SlotFreed, StartableTicket, TICKET_STARTABLE, TicketStartable};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// "Pick up tickets"' state in this daemon run (`AppState::pickup`). A new piece of pickup state goes here, not in
/// `AppState`.
#[derive(Clone, Default)]
pub(crate) struct PickupState {
    /// Tickets auto-start failed to start, with their `updated_at` and the error then: skipped until they change, or
    /// until the user's Try again (PDT-381). Start refusing for now (an overlap, the cap, a blocker) is never one.
    pub(crate) auto_start_failed: std::sync::Arc<std::sync::Mutex<HashMap<String, pdt_core::pickup::FailedStart>>>,
    /// Tickets "Pick up tickets" last passed over for overlapping work in flight (PDT-329): the Board shows why while
    /// it is recent. Each choose replaces its projects' entries.
    pub(crate) pickup_holds: std::sync::Arc<std::sync::Mutex<HashMap<String, PickupHold>>>,
    /// Held by `ticket.start` while it checks and starts (PDT-327): two pickup runs never start the same ticket or go
    /// over a cap together.
    pub(crate) pickup_lock: std::sync::Arc<tokio::sync::Mutex<()>>,
    /// What the pickup watch saw last (startable tickets, tickets in flight, free agent slots), to log what changed.
    pub(crate) pickup_watch: std::sync::Arc<std::sync::Mutex<PickupWatch>>,
}

/// How often the pickup watch looks for tickets that can start and room to start them.
const WATCH_EVERY: Duration = Duration::from_secs(10);

/// The agent sessions running a turn now: conversations with a turn or a message on its way, and agent terminals
/// whose activity is `working`. Idle ones don't count.
pub(crate) fn busy_sessions(st: &AppState) -> HashSet<String> {
    let mut out: HashSet<String> = crate::conversations::busy_ids(st).into_iter().collect();
    out.extend(crate::activity::working_ids(st));
    out
}

/// How many more agents may start a turn for PDT's own work (`usize::MAX` with no cap).
pub(crate) async fn free_slots(st: &AppState) -> usize {
    let cap = st.store.get_host_settings().await.map(|h| h.max_agent_turns).unwrap_or(0);
    if cap == 0 {
        return usize::MAX;
    }
    usize::try_from(cap).unwrap_or(usize::MAX).saturating_sub(busy_sessions(st).len())
}

/// Whether PDT may start another agent turn of its own now.
pub(crate) async fn slot_free(st: &AppState) -> bool {
    free_slots(st).await > 0
}

/// Part of the engine tick: agent steps waiting for a slot run again, oldest first, as many as there are free slots.
pub(crate) async fn admit_waiting(st: &AppState) {
    let Ok(waiting) = st.store.steps_waiting_for_slot().await else { return };
    if waiting.is_empty() {
        return;
    }
    let free = free_slots(st).await;
    for (_, mut step) in waiting.into_iter().take(free) {
        if step.status != StepStatus::Waiting {
            continue;
        }
        let keep = |k: &str| step.wait.get(k).cloned().unwrap_or(Value::Null);
        let (loop_allowed, resume_of, note) = (keep("loopAllowed"), keep("resumeOf"), keep("note"));
        step.status = StepStatus::Pending;
        step.wait = json!({"admitted": true, "loopAllowed": loop_allowed.as_bool() == Some(true),
                           "resumeOf": resume_of, "note": note});
        step.wake_at = None;
        // The step and its run's wake are one write (PDT-131): an admitted step is never left in a run that sleeps.
        if let Err(e) = st.store.put_step_and_wake(&step).await {
            tracing::warn!(step = %step.id, error = %e, "could not admit a step waiting for a slot");
            continue;
        }
        tracing::info!(step = %step.id, "a step waiting for a slot got one");
    }
}

/// Whether an enabled workflow for the project has a trigger on `event_type` (e.g. `attempt.started`: the pipeline's
/// Coder step starts its own agent when a ticket starts).
pub(crate) async fn workflow_listens(st: &AppState, project_id: &str, event_type: &str) -> bool {
    for wf in st.store.enabled_workflows().await.unwrap_or_default() {
        let applies = match wf.scope {
            Scope::Project => wf.project_id.as_deref() == Some(project_id),
            Scope::Host => true,
            Scope::Personal => false,
        };
        if !applies {
            continue;
        }
        if let Ok(Some(doc)) = st.store.workflow_doc(&wf.id, wf.version).await
            && doc.nodes.iter().any(|n| n.kind == event_type)
        {
            return true;
        }
    }
    false
}

/// What the pickup watch saw on its last pass.
#[derive(Default)]
pub(crate) struct PickupWatch {
    /// Startable tickets told as `ticket.startable`, with their `updated_at` then.
    startable: HashMap<String, i64>,
    /// The attempts in flight per project, and its auto-start cap.
    active: HashMap<String, (HashSet<String>, u32)>,
    /// Free agent slots on the host (None before the first pass).
    free: Option<usize>,
    /// The remote instances connected per project (their ids), so one coming back is told (PDT-636).
    connected: HashMap<String, HashSet<String>>,
    /// Each project's remote instances' caps (by instance id), so one rising is told.
    pools: HashMap<String, HashMap<String, u32>>,
}

/// How long a start may take between its attempt and its announcement before the watch calls it half-done.
const HALF_DONE_AFTER_MS: i64 = 2 * 60 * 1000;

/// One pass of the pickup watch (PDT-327), which feeds the built-in "Pick up tickets": starts left half-done are
/// announced; in each project with auto-start on, `ticket.startable` for each ticket that became one auto-start could
/// take (its start delay over, its blocker or conflict gone) and `slot.freed` when a ticket in flight ended (room under
/// the cap, or a hot area free: PDT-329) or its cap rose; and
/// `slot.freed` when an agent slot freed on the host. Nothing is told while pickup is paused.
pub async fn watch_pickup(st: &AppState) {
    repair_half_done_starts(st).await;
    // Pickup paused (a disk almost full, PDT-370): nothing new starts, so nothing is told; once it resumes, every ticket
    // that can start is.
    if crate::pickup_pause::paused(st).await.is_some() {
        return;
    }
    let now = crate::routes::now_ms();
    let Ok(projects) = st.store.list_projects().await else { return };
    let mut startable: HashMap<String, i64> = HashMap::new();
    let mut active: HashMap<String, (HashSet<String>, u32)> = HashMap::new();
    let Ok(in_flight) = st.store.list_active_attempts().await else { return };
    let mut events: Vec<NewLogEvent> = vec![];
    let (seen, was_active, was_connected, was_pools) = {
        let w = st.pickup.pickup_watch.lock().unwrap_or_else(|e| e.into_inner());
        (w.startable.clone(), w.active.clone(), w.connected.clone(), w.pools.clone())
    };
    let instances = st.store.list_remote_instances(None).await.unwrap_or_default();
    let mut connected: HashMap<String, HashSet<String>> = HashMap::new();
    let mut pools: HashMap<String, HashMap<String, u32>> = HashMap::new();
    for p in projects {
        let Ok(settings) = st.store.get_project_settings(&p.id).await else { continue };
        let policy = settings.policy;
        if policy.auto_start == AutoStart::Off {
            drop_pickup_holds(st, &p.id);
            continue;
        }
        let now_active: HashSet<String> =
            in_flight.iter().filter(|a| a.project_id == p.id).map(|a| a.attempt.id.clone()).collect();
        let cap = policy.auto_start_cap();
        let now_connected: HashSet<String> = instances
            .iter()
            .filter(|i| {
                i.project_id == p.id && i.state(st.link.protocol(), now) == pdt_core::link::LinkState::Connected
            })
            .map(|i| i.instance_id.clone())
            .collect();
        let back = was_connected.get(&p.id).is_some_and(|before| now_connected.iter().any(|i| !before.contains(i)));
        connected.insert(p.id.clone(), now_connected);
        let now_pools: HashMap<String, u32> =
            instances.iter().filter(|i| i.project_id == p.id).map(|i| (i.instance_id.clone(), i.pool_cap())).collect();
        let pool_rose = was_pools
            .get(&p.id)
            .is_some_and(|before| now_pools.iter().any(|(id, c)| before.get(id).is_some_and(|b| c > b)));
        pools.insert(p.id.clone(), now_pools);
        let freed = match was_active.get(&p.id) {
            Some((before, _)) if before.iter().any(|a| !now_active.contains(a)) => Some("attempt"),
            Some((_, was_cap)) if cap > *was_cap || pool_rose => Some("cap"),
            // A remote instance came back (or was resumed): tickets waiting for it can start.
            _ if back => Some("instance"),
            _ => None,
        };
        active.insert(p.id.clone(), (now_active, cap));
        if let Some(reason) = freed {
            let payload = SlotFreed { project_id: Some(p.id.clone()), reason: reason.into() };
            let mut e = NewLogEvent::new(SLOT_FREED, format!("{reason}:{}:{now}", p.id), "pickup", payload);
            e.project_id = Some(p.id.clone());
            events.push(e);
        }
        let q = TicketQuery {
            project: Some(p.id.clone()),
            stage: Some("todo,ready".into()),
            has_parts: Some(false),
            limit: Some(200),
            ..Default::default()
        };
        let Ok(filter) = q.validate() else { continue };
        let Ok(idx) = crate::overlap::index(st, Some(&p.id)).await else { continue };
        let Ok(mut page) = st.store.query_tickets(&filter).await else { continue };
        for t in page.items.iter_mut() {
            idx.apply_summary(t);
            if !(pdt_core::policy::startable(t) && settles_at(&policy, t) <= now) {
                continue;
            }
            // A part of an external ticket not let in yet waits with it (PDT-937): told once the ticket is let in.
            if !matches!(crate::untrusted::held_back_by(st, t).await, Ok(None)) {
                continue;
            }
            startable.insert(t.id.clone(), t.updated_at);
            if seen.get(&t.id) == Some(&t.updated_at) {
                continue;
            }
            let ticket = StartableTicket {
                id: t.id.clone(),
                key: t.key.clone(),
                title: t.title.clone(),
                stage: t.stage.as_str().into(),
                priority: t.priority.as_str().into(),
                labels: t.labels.clone(),
            };
            let payload = TicketStartable { project_id: p.id.clone(), ticket };
            let mut e =
                NewLogEvent::new(TICKET_STARTABLE, format!("{}:{}:{now}", t.id, t.updated_at), "pickup", payload);
            e.project_id = Some(p.id.clone());
            events.push(e);
        }
    }
    let free = free_slots(st).await;
    let was_free = st.pickup.pickup_watch.lock().unwrap_or_else(|e| e.into_inner()).free;
    if was_free == Some(0) && free > 0 {
        let payload = SlotFreed { project_id: None, reason: "agent".into() };
        events.push(NewLogEvent::new(SLOT_FREED, format!("agent:{now}"), "pickup", payload));
    }
    for e in &events {
        if let Err(x) = st.store.emit_event(e, now).await {
            // Logged once writes work again (PDT-323); the watch moves on.
            tracing::warn!(event = %e.kind, error = %x, "could not log a pickup event");
        }
    }
    let mut w = st.pickup.pickup_watch.lock().unwrap_or_else(|e| e.into_inner());
    (w.startable, w.active, w.free, w.connected, w.pools) = (startable, active, Some(free), connected, pools);
}

/// Announces starts left half-done (PDT-327): an attempt and worktree made, but its `attempt.started` never logged
/// (pdtd stopped, or the write failed, before Start announced it), so no workflow took it over. Only attempts at least
/// [`HALF_DONE_AFTER_MS`] old (a Start still making its session announces it itself) and younger than the event log
/// keeps events.
pub(crate) async fn repair_half_done_starts(st: &AppState) {
    let now = crate::routes::now_ms();
    let since = now - pdt_store::EVENT_RETENTION_MS / 2;
    let Ok(half_done) = st.store.unannounced_starts(since, now - HALF_DONE_AFTER_MS).await else { return };
    for (ticket, events) in half_done {
        match st.store.announce_events(&events, now).await {
            Ok(()) => tracing::warn!(ticket = %ticket, "announced a start that was left half-done"),
            Err(e) => tracing::warn!(ticket = %ticket, error = %e, "could not announce a start left half-done"),
        }
    }
}

/// pdtd's pickup watch loop.
pub async fn run_pickup_watch(st: AppState) {
    crate::loops::run_every(st, "pickup", WATCH_EVERY, crate::loops::Start::AfterOnePeriod, |st| async move {
        watch_pickup(&st).await
    })
    .await
}

/// Who owns each ticket's current workflow step, by ticket id: a persona's session at work, a
/// question or stall waiting on the user, a manual step or gate (theirs), or a step waiting for a slot.
pub(crate) async fn ticket_agents(st: &AppState) -> HashMap<String, TicketAgent> {
    let rank = |s: TicketAgentState| match s {
        TicketAgentState::Asking => 0,
        TicketAgentState::Held | TicketAgentState::Stalled | TicketAgentState::LoggedOut => 1,
        TicketAgentState::Yours => 2,
        TicketAgentState::Working | TicketAgentState::Background => 3,
        TicketAgentState::Queued => 4,
    };
    let mut out: HashMap<String, TicketAgent> = HashMap::new();
    let mut put = |ticket: String, a: TicketAgent| {
        if out.get(&ticket).is_none_or(|old| rank(a.state) < rank(old.state)) {
            out.insert(ticket, a);
        }
    };
    let busy = busy_sessions(st);
    for a in st.store.active_agent_steps().await.unwrap_or_default() {
        let Some(ticket) = a.ticket_id.clone() else { continue };
        let state = match a.state {
            AgentStepState::Working => TicketAgentState::Working,
            AgentStepState::Asking => TicketAgentState::Asking,
            AgentStepState::Stalled => TicketAgentState::Stalled,
            AgentStepState::Manual => TicketAgentState::Yours,
            AgentStepState::WaitingLogin => TicketAgentState::LoggedOut,
            AgentStepState::Done => continue,
        };
        let session_busy = a.session_id.as_ref().is_some_and(|s| busy.contains(s));
        // Its turn ended while background tasks run (PDT-142): what they are now, else as of the turn end.
        let (state, background) = match a.background_since {
            Some(_) if state == TicketAgentState::Working && !session_busy => {
                let now: Vec<String> = a
                    .session_id
                    .as_deref()
                    .and_then(|sid| crate::conversations::background(st, sid))
                    .map(|b| b.tasks.into_iter().map(|t| t.description).collect())
                    .unwrap_or_default();
                (TicketAgentState::Background, if now.is_empty() { a.background.clone() } else { now })
            }
            // Which agent isn't logged in (PDT-604).
            _ if state == TicketAgentState::LoggedOut => {
                let agent = match a.session_id.as_deref() {
                    Some(sid) => st.store.get_session(sid).await.ok().flatten().and_then(|s| s.agent),
                    None => None,
                };
                (state, vec![crate::agent_login::label(st, agent.unwrap_or(AgentKind::Claude)).await])
            }
            _ => (state, vec![]),
        };
        put(
            ticket,
            TicketAgent {
                persona: Some(a.persona_name.clone()),
                state,
                session_id: a.session_id.clone(),
                busy: session_busy,
                run_id: Some(a.run_id.clone()),
                background,
            },
        );
    }
    for item in st.store.open_inbox_items(None).await.unwrap_or_default() {
        let Some(ticket) = item.ticket_id.clone() else { continue };
        // An agent's question still open after its step moved on (PDT-628): the ticket waits on the answer. (While
        // its step asks, the step above says so.)
        if item.holds_ticket() {
            let step = match item.step_id.as_deref() {
                Some(id) => st.store.get_agent_step(id).await.ok().flatten(),
                None => None,
            };
            put(
                ticket,
                TicketAgent {
                    persona: step.as_ref().map(|a| a.persona_name.clone()),
                    state: TicketAgentState::Held,
                    session_id: item.session_id.clone(),
                    busy: false,
                    run_id: item.run_id.clone(),
                    background: vec![],
                },
            );
            continue;
        }
        if item.kind == InboxKind::Gate {
            // A gate about a stalled ticket (PDT-510: CI cancelled with nothing running, or idle) shows the ticket
            // stalled, named by what stalled (`who`: CI, the ticket).
            let stalled = item.group == InboxGroup::Stalled;
            let who = item.body.get("who").and_then(Value::as_str).map(String::from);
            put(
                ticket,
                TicketAgent {
                    persona: who.filter(|_| stalled),
                    state: if stalled { TicketAgentState::Stalled } else { TicketAgentState::Yours },
                    session_id: None,
                    busy: false,
                    run_id: item.run_id.clone(),
                    background: vec![],
                },
            );
        }
    }
    // Steps that wait to start until their agent is logged in (PDT-604).
    for (ticket, step) in st.store.steps_waiting_for_login().await.unwrap_or_default() {
        let Some(ticket) = ticket else { continue };
        let persona = step.wait.get("persona").and_then(Value::as_str).map(String::from);
        let agent = step.wait.get("login").and_then(Value::as_str).and_then(AgentKind::parse_stored);
        put(
            ticket,
            TicketAgent {
                persona,
                state: TicketAgentState::LoggedOut,
                session_id: None,
                busy: false,
                run_id: Some(step.run_id.clone()),
                background: vec![crate::agent_login::label(st, agent.unwrap_or(AgentKind::Claude)).await],
            },
        );
    }
    for (ticket, step) in st.store.steps_waiting_for_slot().await.unwrap_or_default() {
        let Some(ticket) = ticket else { continue };
        let persona = step.wait.get("persona").and_then(Value::as_str).map(String::from);
        put(
            ticket,
            TicketAgent {
                persona,
                state: TicketAgentState::Queued,
                session_id: None,
                busy: false,
                run_id: Some(step.run_id.clone()),
                background: vec![],
            },
        );
    }
    out
}

/// Fills in `auto_start_at` on tickets of a list (overlaps first: they decide whether a ticket can start), with each
/// project's policy.
pub(crate) async fn apply_auto_start(st: &AppState, items: &mut [TicketSummary]) {
    let now = crate::routes::now_ms();
    // No countdown while pickup is paused: the tickets it would take say why instead (PDT-370).
    let paused = if items.is_empty() { None } else { crate::pickup_pause::paused(st).await };
    let mut policies: HashMap<String, Option<pdt_core::policy::ProjectPolicy>> = HashMap::new();
    for t in items.iter_mut() {
        if !policies.contains_key(&t.project_id) {
            let p = st.store.get_project_settings(&t.project_id).await.ok().map(|s| s.policy);
            policies.insert(t.project_id.clone(), p);
        }
        let policy = policies[&t.project_id].as_ref();
        t.auto_start_at = policy.filter(|_| paused.is_none()).and_then(|p| auto_start_at(p, t, now));
        t.pickup_paused = paused
            .as_ref()
            .filter(|_| policy.is_some_and(|p| pdt_core::policy::takes_stage(p, t) && pdt_core::policy::startable(t)))
            .map(|p| p.reason.clone());
    }
    apply_pickup_holds(st, items, &policies, now);
}

/// Why a choose passed a ticket over: overlapping work in flight (PDT-329), or where it runs (PDT-636).
#[derive(Debug, Clone)]
pub(crate) struct PickupHold {
    pub project_id: String,
    pub why: String,
    /// When that choose ran.
    pub at: i64,
    /// The remote instance it waits for to come back online (its id, PDT-636).
    pub waits_for: Option<String>,
}

/// How long a hold shows after the choose that made it: the built-in runs every minute, so a hold no choose has
/// renewed for this long belongs to a pickup that stopped (auto-start turned off, the workflow disabled, the ticket
/// out of its filter).
pub(crate) const PICKUP_HOLD_SHOWN_MS: i64 = 3 * 60 * 1000;

/// Fills in `pickup_hold` on tickets of a list that could still start: why pickup recently passed them over for
/// overlap; and `pickup_failed` on those it passes over because their start failed and they haven't changed since
/// (PDT-381), in projects whose auto-start is on.
fn apply_pickup_holds(
    st: &AppState,
    items: &mut [TicketSummary],
    policies: &HashMap<String, Option<pdt_core::policy::ProjectPolicy>>,
    now: i64,
) {
    let holds = st.pickup.pickup_holds.lock().unwrap_or_else(|e| e.into_inner());
    let failed = st.pickup.auto_start_failed.lock().unwrap_or_else(|e| e.into_inner());
    for t in items {
        let could_start = matches!(t.stage, TicketStage::Todo | TicketStage::Ready)
            && t.attempt.as_ref().is_none_or(|a| a.state != pdt_core::ticket::AttemptState::Active);
        t.pickup_hold =
            holds.get(&t.id).filter(|h| could_start && now - h.at < PICKUP_HOLD_SHOWN_MS).map(|h| h.why.clone());
        let auto_start =
            policies.get(&t.project_id).and_then(Option::as_ref).is_some_and(|p| p.auto_start != AutoStart::Off);
        t.pickup_failed =
            failed.get(&t.id).filter(|f| could_start && auto_start && f.holds(t.updated_at)).map(|f| f.error.clone());
    }
}

/// Forgets that auto-start failed to start `ticket_id` (Try again, PDT-381): its next run tries it, and the pickup
/// watch tells `ticket.startable` for it again on its next pass.
pub(crate) fn forget_failed_start(st: &AppState, ticket_id: &str) {
    st.pickup.auto_start_failed.lock().unwrap_or_else(|e| e.into_inner()).remove(ticket_id);
    st.pickup.pickup_watch.lock().unwrap_or_else(|e| e.into_inner()).startable.remove(ticket_id);
}

/// Forgets the holds of `project_id` (its auto-start is off: nothing picks its tickets up).
fn drop_pickup_holds(st: &AppState, project_id: &str) {
    st.pickup.pickup_holds.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, h| h.project_id != project_id);
}

/// Fills in `agent` on tickets of a list.
pub(crate) async fn apply_agents(st: &AppState, items: &mut [TicketSummary]) {
    if items.is_empty() {
        return;
    }
    let agents = ticket_agents(st).await;
    for t in items {
        t.agent = agents.get(&t.id).cloned();
    }
}
