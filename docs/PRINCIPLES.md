# Kaboome – Design principles

Decided 2026-12-05. These principles take precedence over [ARCHITECTURE.md](../ARCHITECTURE.md)
where the two disagree; the section "Impact on the current architecture" lists where that is the case
until the architecture document is rewritten.

## 1. Focus blocks instead of task blocks

- Kaboome no longer schedules tasks one by one. It reserves **focus blocks**: time in which you work on
  whatever tasks you chose for that day.
- A focus block belongs to no task. The scheduler only makes sure that the focus time of a day (and up
  to each deadline) **adds up** to the remaining effort of the tasks committed to it.
- What you actually work on is recorded as before: starting a task inside a focus block creates actual
  time for that task (see 5).

## 2. The user commits, not the scheduler

- On the left is a **categorized task list** (e.g. household, work, errands, per group).
- Distributing tasks onto the coming days is a **deliberate act of the user**: drag a task onto a day.
  Choosing it yourself is what creates commitment.
- Kaboome never assigns a task to a day on its own. It may warn ("Thursday needs 5 h of focus, only 3 h
  are free") and suggest, but the decision stays with the user.
- **Meetings that schedule themselves** (added 2027-01, #277): for a meeting with others the user can commit to a rule
  instead of a time: who, how often, the best time and the allowed ones. Kaboome then only picks the time within it, and
  sends the invitations the user has confirmed for that rule. It moves no task, and a meeting moves only if a guest
  declines or the user takes the time for something else. What the user does by hand always counts.

## 3. The assistant helps plan, with context

- On the desktop the AI supports planning. As before it reads the calendar; in addition it reads
  **states** and anything else that lies in the folder.
- A **daily routine** (planning session) in which the agent first gathers context:
  - calendars and event calendars (local events, school holidays, a club's schedule …),
  - the **state** of the user: sick, away from home, looking after the kids, low energy …,
  - what it has **learned over time**: how often groceries are bought, which chores come up how often,
    how long things really take compared to the estimate.
- It then proposes a plan for the day or the next days. Proposals go through the review as before; the
  commitment (2) stays with the user.
- What the agent learns lives in the folder as plain files the user can read and correct, not in a
  hidden model state.
- **Local by default.** The local model cannot reach the network. The user may choose **Claude** instead, per
  device and only after a dialog that says what then goes to Anthropic; the chat always shows it. Decided
  2026-12-29 (#97). Whatever model answers, it has the same tools and only proposes.
- **Other clients.** An MCP client may use the reading tools once the user has confirmed, per device, that it and
  its model then see what they return. Suggesting changes is a separate switch, and they wait in the review. It does
  not get the chats with the assistant, and it can neither read nor write what the assistant learned from them.
  Decided 2026-12-29 (#148).

## 4. Groups

- A **group** is a shared calendar plus its task list. The task list is synced through that same
  calendar, encrypted.
- Prerequisite: a calendar shared with the group members at Google (or Outlook), and a **group key**
  shared among the members with which the records in it are encrypted and decrypted.
- Typical use: share calendar and tasks with your partner, e.g. a common shopping list or household
  chores.
- Every member sees the group's tasks in the task list under its own category and commits to them
  like to their own tasks.

## 5. Done means gone

- A task that is done **disappears from the list completely**.
- The only thing that remains is a **calendar entry** of the actual time, if work on it actually took
  place. That entry carries the task's title, so the past stays readable without the task.
- Recurring tasks: the occurrence disappears, the series stays.

## 6. Loud until acted on

- When Kaboome notices that a **free window** has begun (no event, nothing running), it keeps making
  noise until a task has been **chosen and started**, or the user says **"not now"**. That is an answer like any
  other: this free window stays quiet on all their devices, the next one alerts again. *(Changed 2026-12-30.)*
- Reminders (e.g. drinking water) are likewise loud until they are **acknowledged**.
- Not "nag once and forget": the state "unacknowledged" is kept, repeated and synced, so acknowledging on
  one device silences the others.

## 7. Follow up on yesterday

- The agent finds focus time and committed tasks of yesterday that were **not explicitly checked off**.
- It encourages the user to either **log after the fact** what did happen, or, if it really did not
  happen, to rethink the task: **split it into smaller steps**, move it, or drop it.

## Impact on the current architecture

| Area | Today (ARCHITECTURE.md) | Under these principles |
|---|---|---|
| Scheduler | Greedy per task, blocks `RELATED-TO` a task, chunk sizes, priority order | Capacity planner: places untied focus blocks so that each day covers its committed effort, and each deadline its remaining effort. `X-KABOOME-MIN-CHUNK`/`MAX-CHUNK` and the per-task block IDs go away |
| Task model | No day assignment | New properties: the day a task is committed to (e.g. `X-KABOOME-DAY`), optionally a focus block, and a category |
| Deadline pressure | Task blocks turn from free to busy | Applies to focus blocks of a day whose committed tasks are under pressure |
| Actual time | Running/worked block on a task | Unchanged in principle, but it is now the **only** trace of a done task, so it must carry the title itself |
| Done tasks | `STATUS:COMPLETED`, stay in the folder, can be reopened | Deleted (tombstone) on done; reopening means recreating from the actual-time entry |
| Missed blocks | Dashed outline of a missed task block | Focus time without actual time, and committed tasks not done, feed principle 7 |
| Reminders | Shown once, nothing stored | Acknowledgement state per reminder, synced (e.g. in `X-KABOOME-TICKS`), repeated until acknowledged |
| Free-window alarm | Does not exist | New: detection of a free window, persistent alarm until a task is started |
| Sync medium | One data calendar in `private`, one key `K` | Additionally one shared calendar and one key per group. Group records need their own key and their own ID key, so `kb_id`s do not reveal anything across groups. Group members' busy times are shared as blockers |
| States | Do not exist | New encrypted record kind: state with period and rules for recurring tasks, learned by the agent, synced to all devices |
| Assistant | Chat with read and propose tools | Plus a planning routine, read access to states and learned frequencies in the folder, and a follow-up on yesterday |

## Decisions on the details

Settled 2026-12-05.

1. **Free window**: every gap of at least 15 minutes between busy events while awake (sleep is a busy event,
   see "No fixed working hours"). Whoever wants quiet creates a "free time" event,
   or answers "not now" (added 2026-12-30), which enters nothing in the calendar.
   *Changed 2026-12-29*: fixed working hours are **optional**. The default stays as above: any time without a busy
   event is available. Whoever prefers fixed hours chooses weekdays and hours in the setup or in the settings; focus
   time is then planned, and free windows are announced, only within them.
2. **Categories**: freely named by the user, plus one category per group, created automatically.
3. **Committing**: to a day. Optionally a task can also be pinned to a specific focus block of that day.
4. **Tasks with a deadline but no day**: Kaboome and the agent warn about them, but reserve no focus time.
   The decision stays with the user (principle 2).
5. **Group key exchange**: QR code in person, like device pairing (QR code plus access to the shared
   calendar, valid for 5 minutes).
6. **Leaving a group**: turning off the sharing at Google is enough, because the person loses the data
   source the key could decrypt. Optionally, the personal key and every group key can be **rotated** at any
   time (re-encrypting all records, as with the yearly rotation of `K`).
7. **Visibility in a group**: members see the group calendar and task list, and in addition each other's
   **busy times** (without content), so shared chores can be planned around them.
8. **States**: a structured record (state, from, until) together with the **rules** that go with it: which
   recurring tasks are adjusted, paused or added while the state lasts (sick: no workout, more rest;
   childcare: shorter focus blocks …). These rules are learned from the conversations with the agent and can
   be read and corrected by the user. States sync like other records, so every device knows them. In the
   app they are ordinary entries in a calendar of their own ("States"), which can repeat like any event.
9. **Android**: shows the results: current states, the tasks committed to each day, focus blocks and the hints
   about yesterday. Since 2026-12-29 (#97) it also has the assistant, with a small model on the phone itself,
   fully offline. Longer planning with the folder, context files and skills stays on the desktop.

## Optional mail client

A connected calendar grants no mailbox access. Users can choose invitation
detection only or explicitly enable the full mail client on each device.
Only that second action requests permission to modify and send mail. Keep
credentials, headers and message content encrypted in the local vault, outside
the data calendar, the agent workspace and logs. Treat message content as
untrusted text and never load remote images or scripts.

Sending always requires an explicit action on the visible draft. Suggestions,
including free times, remain editable. Never send automatically or retry a send
whose outcome is uncertain. Archive, trash, reminder and task actions also
require a deliberate choice. A proposed meeting still needs review.
