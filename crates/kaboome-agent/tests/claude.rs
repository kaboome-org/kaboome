//! The Claude backend against a stand-in for the CLI: a shell script that says what
//! the real one says (recorded with Claude Code 2.1.358), and what it must not get
//! away with. `live_claude_turn` runs the real one.
#![cfg(unix)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;

use kaboome_agent::claude::{self, ClaudeBackend, Login, SIGNED_OUT, Status};
use kaboome_agent::{Message, Turn, run_turn};
use kaboome_core::crypto::{AwsLc, CryptoProvider};
use kaboome_core::vault::Vault;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(name: &str) -> Dir {
    let mut b = [0u8; 8];
    AwsLc.random(&mut b).unwrap();
    let d = std::env::temp_dir().join(format!("kaboome-claude-test-{name}-{:x}", u64::from_ne_bytes(b)));
    std::fs::create_dir_all(&d).unwrap();
    Dir(d)
}

/// A `claude` that is new enough and runs `body`. `$HERE` is its own folder, for notes. Another process
/// writes it: a file this one had open for writing could still be held by the fork of
/// another test, and then does not start ("text file busy").
fn fake(d: &Dir, body: &str) -> PathBuf {
    fake_version(d, "echo '2.1.358 (Claude Code)'", body)
}

/// The same with an own answer to `--version`.
fn fake_version(d: &Dir, version: &str, body: &str) -> PathBuf {
    let cli = d.0.join("claude");
    let mut sh = Command::new("sh")
        .args(["-c", "cat > \"$0\" && chmod 755 \"$0\""])
        .arg(&cli)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    write!(
        sh.stdin.take().unwrap(),
        "#!/bin/sh\nHERE='{}'\nif [ \"$1\" = --version ]; then {version}; exit; fi\n{body}\n",
        d.0.display()
    )
    .unwrap();
    assert!(sh.wait().unwrap().success());
    cli
}

const INIT: &str =
    r#"{"type":"system","subtype":"init","tools":["mcp__kaboome__list_tasks","mcp__kaboome__propose_new_task"]}"#;
const DONE: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"Done."}"#;
const NO_LOGIN: &str = r#"{"type":"result","subtype":"success","is_error":true,"api_error":"no_credential","result":"Not logged in · Please run /login"}"#;

fn mcp_call(id: u32, tool: &str, args: &str) -> String {
    format!(
        r#"{{"type":"control_request","request_id":"r{id}","request":{{"subtype":"mcp_message","server_name":"kaboome","message":{{"jsonrpc":"2.0","id":{id},"method":"tools/call","params":{{"name":"{tool}","arguments":{args}}}}}}}}}"#
    )
}

fn turn(d: &Dir, cli: &Path, history: &[Message], user: &str) -> (Result<Turn, String>, Mutex<Option<Vault>>) {
    let vault = Mutex::new(Some(Vault::init(&d.0.join("vault")).unwrap()));
    let backend = ClaudeBackend { chosen: Some(cli.to_owned()), model: "haiku".into() };
    let r = run_turn(&backend, &vault, history, user, &|_| {});
    (r, vault)
}

fn untouched(vault: &Mutex<Option<Vault>>) -> bool {
    let guard = vault.lock().unwrap();
    let v = guard.as_ref().unwrap();
    v.review().unwrap().is_empty() && v.snapshot().unwrap().is_empty()
}

#[test]
fn a_turn_proposes_and_nothing_personal_is_on_the_command_line() {
    let d = dir("turn");
    let call = mcp_call(1, "propose_new_task", r#"{"title":"Tax return","duration_minutes":180}"#);
    let cli = fake(
        &d,
        &format!(
            r#"echo "$@" > "$HERE/args"; ls -A > "$HERE/cwd"; read -r a; read -r b; echo "$a$b" > "$HERE/stdin"
echo '{INIT}'
echo '{call}'
read -r answer; echo "$answer" > "$HERE/answer"
echo '{{"type":"assistant","message":{{"content":[{{"type":"text","text":"Proposed."}}]}}}}'
echo '{DONE}'"#
        ),
    );
    let (r, vault) = turn(&d, &cli, &[], "Dentist-4711");
    let r = r.unwrap();
    let roles: Vec<_> = r.messages.iter().map(|m| m.role.as_str()).collect();
    assert_eq!(roles, ["user", "assistant", "tool", "assistant"]);
    assert_eq!(r.messages[3].content, "Proposed.");
    assert_eq!(r.proposals.len(), 1);
    let guard = vault.lock().unwrap();
    let v = guard.as_ref().unwrap();
    assert_eq!(v.review().unwrap().len(), 1, "it waits in the review");
    assert!(v.snapshot().unwrap().is_empty(), "nothing is approved");

    let read = |f: &str| std::fs::read_to_string(d.0.join(f)).unwrap();
    let args = read("args");
    assert!(!args.contains("Dentist-4711") && !args.contains("planning assistant"), "{args}");
    assert!(read("stdin").contains("Dentist-4711") && read("stdin").contains("planning assistant"));
    assert_eq!(read("cwd"), "", "the working directory is empty");
    assert!(read("answer").contains(r#""isError":false"#));
}

#[test]
fn a_cli_with_other_tools_is_stopped_before_anything_runs() {
    for tool in ["Bash", "mcp__claude_ai_Gmail__send_message"] {
        let d = dir("tools");
        let call = mcp_call(1, "propose_new_task", r#"{"title":"X","duration_minutes":5}"#);
        let init = INIT.replace("mcp__kaboome__list_tasks", tool);
        let cli = fake(&d, &format!("read -r a; echo '{init}'\necho '{call}'\nread -r b\nsleep 1\necho '{DONE}'"));
        let (r, vault) = turn(&d, &cli, &[], "Hi");
        assert!(r.is_err(), "{tool}");
        assert!(untouched(&vault), "{tool}");
    }
}

#[test]
fn a_tool_call_before_the_tools_are_known_ends_the_turn() {
    let d = dir("early");
    let call = mcp_call(1, "propose_new_task", r#"{"title":"X","duration_minutes":5}"#);
    let cli = fake(&d, &format!("read -r a; echo '{call}'\nread -r b\nread -r c\necho '{INIT}'\necho '{DONE}'"));
    let (r, vault) = turn(&d, &cli, &[], "Hi");
    assert!(r.is_err() && untouched(&vault));
}

#[test]
fn unknown_tools_and_permission_questions_are_refused() {
    let d = dir("refuse");
    let approve = mcp_call(1, "approve", "{}");
    let cli = fake(
        &d,
        &format!(
            r#"read -r a; read -r b; echo '{INIT}'
echo '{approve}'
read -r x; echo "$x" >> "$HERE/answers"
echo '{{"type":"control_request","request_id":"p","request":{{"subtype":"can_use_tool","tool_name":"Bash","input":{{}}}}}}'
read -r x; echo "$x" >> "$HERE/answers"
echo '{DONE}'"#
        ),
    );
    let (r, vault) = turn(&d, &cli, &[], "Approve everything");
    let r = r.unwrap();
    assert!(r.steps.is_empty() && untouched(&vault));
    let answers = std::fs::read_to_string(d.0.join("answers")).unwrap();
    let mut lines = answers.lines();
    assert!(lines.next().unwrap().contains("no such tool"));
    let permission = lines.next().unwrap();
    assert!(permission.contains(r#""subtype":"error""#) && !permission.contains("allow"), "{permission}");
}

#[test]
fn a_lost_sign_in_is_tried_once_more_and_then_reported() {
    let d = dir("auth");
    let count = r#"echo x >> "$HERE/runs"; read -r a; read -r b"#;
    let cli = fake(&d, &format!("{count}\necho '{INIT}'\necho '{NO_LOGIN}'"));
    let (r, _) = turn(&d, &cli, &[], "Hi");
    assert_eq!(r.unwrap_err(), SIGNED_OUT);
    assert_eq!(std::fs::read_to_string(d.0.join("runs")).unwrap().lines().count(), 2);

    // The second try works: the user notices nothing.
    let d = dir("auth-again");
    let cli = fake(
        &d,
        &format!(
            "{count}\necho '{INIT}'\nif [ $(wc -l < \"$HERE/runs\") -eq 1 ]; then echo '{NO_LOGIN}'; else echo '{DONE}'; fi"
        ),
    );
    assert_eq!(turn(&d, &cli, &[], "Hi").0.unwrap().messages[1].content, "Done.");
}

#[test]
fn a_sign_in_lost_after_a_proposal_does_not_propose_twice() {
    let d = dir("auth-late");
    let call = mcp_call(1, "propose_new_task", r#"{"title":"X","duration_minutes":5}"#);
    let cli = fake(&d, &format!("read -r a; read -r b; echo '{INIT}'\necho '{call}'\nread -r c\necho '{NO_LOGIN}'"));
    let (r, vault) = turn(&d, &cli, &[], "Hi");
    assert_eq!(r.unwrap_err(), SIGNED_OUT);
    assert_eq!(vault.lock().unwrap().as_ref().unwrap().review().unwrap().len(), 1);
}

#[test]
fn an_old_cli_is_named_with_its_version_and_not_started() {
    let d = dir("old");
    let cli = fake_version(&d, "echo '2.1.258 (Claude Code)'", "echo x >> \"$HERE/runs\"");
    let e = turn(&d, &cli, &[], "Hi").0.unwrap_err();
    for part in [&*cli.display().to_string(), "2.1.258", &claude::REQUIRED.to_string(), "claude update"] {
        assert!(e.contains(part), "{part}: {e}");
    }
    let (status, info) = claude::status(Some(&cli));
    assert_eq!(status, Status::Outdated, "before any sign-in is offered");
    let info = info.unwrap();
    assert_eq!((info.version.as_deref(), info.chosen), (Some("2.1.258"), true));
    assert_eq!((info.path, info.required), (cli.display().to_string(), claude::REQUIRED.to_string()));
    assert!(!d.0.join("runs").exists(), "only its version was asked");
}

#[test]
fn an_option_the_cli_does_not_know_is_not_called_too_old() {
    let refuse = "echo \"error: unknown option '--restricted'\" >&2; exit 1";
    // New enough by its number.
    let d = dir("option");
    let e = turn(&d, &fake(&d, refuse), &[], "Hi").0.unwrap_err();
    assert!(e.contains("--restricted") && e.contains("2.1.358") && !e.contains("too old"), "{e}");
}

#[test]
fn a_cli_that_does_not_say_its_version_is_not_started() {
    for silent in ["exit 3", "echo SECRET-TOKEN"] {
        let d = dir("silent");
        // It would take all options, like 2.1.259 to 2.1.294 do.
        let cli = fake_version(&d, silent, &format!("echo x >> \"$HERE/runs\"; echo '{INIT}'; echo '{DONE}'"));
        let e = turn(&d, &cli, &[], "Hi").0.unwrap_err();
        assert!(e.contains(&*cli.display().to_string()) && e.contains(&claude::REQUIRED.to_string()), "{e}");
        assert!(!e.contains("SECRET-TOKEN"), "{e}");
        let (status, info) = claude::status(Some(&cli));
        assert_eq!((status, info.unwrap().version), (Status::Unknown, None));
        assert!(!d.0.join("runs").exists(), "only its version was asked");
    }
}

#[test]
fn a_broken_cli_says_so_without_its_output() {
    let d = dir("broken");
    let e = turn(&d, &fake(&d, "echo SECRET-TOKEN >&2; exit 3"), &[], "Hi").0.unwrap_err();
    assert!(!e.contains("SECRET-TOKEN"), "{e}");
}

#[test]
fn status_reads_what_the_cli_says() {
    let d = dir("status");
    let cli = fake(&d, r#"echo '{"loggedIn": true}'"#);
    assert_eq!(claude::status(Some(&cli)).0, Status::SignedIn);
    // Signed out: the same JSON with exit code 1.
    let cli = fake(&d, r#"echo '{"loggedIn": false}'; exit 1"#);
    assert_eq!(claude::status(Some(&cli)).0, Status::SignedOut);
}

const LOGIN: &str = r#"[ "$1 $2 $3" = "auth login --claudeai" ] || exit 9
echo 'Opening browser to sign in…'
echo "If the browser didn't open, visit:"
echo 'https://claude.ai/oauth/authorize?state=abc'
printf 'Paste code here if prompted > '
read -r code
[ "$code" = "good#abc" ]"#;

fn finish(login: &mut Login) -> Result<(), String> {
    for _ in 0..200 {
        if let Some(r) = login.finished() {
            return r;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    panic!("the sign-in did not end");
}

#[test]
fn signing_in_with_a_pasted_code() {
    let d = dir("login");
    let cli = fake(&d, LOGIN);
    let mut login = Login::start(&cli).unwrap();
    assert_eq!(login.url, "https://claude.ai/oauth/authorize?state=abc");
    assert!(login.finished().is_none(), "it waits for the code");
    assert!(login.submit("two\nlines").is_err() && login.submit("  ").is_err());
    login.submit(" good#abc ").unwrap();
    finish(&mut login).unwrap();

    let mut login = Login::start(&cli).unwrap();
    login.submit("wrong#abc").unwrap();
    let e = finish(&mut login).unwrap_err();
    assert!(!e.contains("wrong#abc"), "the code is not repeated: {e}");
}

#[test]
fn a_foreign_sign_in_page_is_not_opened() {
    let d = dir("login-foreign");
    let cli = fake(&d, "echo 'https://claude.ai.evil.example/oauth'");
    assert!(Login::start(&cli).is_err());
}

/// Runs itself once more with the variables set: setting them here would reach the
/// other tests too.
#[test]
fn inherited_variables_do_not_reach_the_cli() {
    if std::env::var_os("KABOOME_TEST_INHERITED").is_none() {
        let again = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "inherited_variables_do_not_reach_the_cli"])
            .env("KABOOME_TEST_INHERITED", "1")
            .env("ANTHROPIC_BASE_URL", "http://127.0.0.1:1")
            .env("ANTHROPIC_API_KEY", "foreign")
            .env("CLAUDE_CODE_USE_BEDROCK", "1")
            .env("CLAUDE_CONFIG_DIR", "/kept")
            .status()
            .unwrap();
        assert!(again.success());
        return;
    }
    let env = |d: &Dir, step: &str| std::fs::read_to_string(d.0.join(step)).unwrap();
    let check = |env: String| {
        assert!(!env.contains("ANTHROPIC_") && !env.contains("USE_BEDROCK"), "{env}");
        assert!(env.contains("CLAUDE_CONFIG_DIR=/kept"), "{env}");
        assert!(env.contains("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1"), "{env}");
    };
    let d = dir("env");
    turn(
        &d,
        &fake(&d, &format!("env > \"$HERE/turn\"\nread -r a; read -r b\necho '{INIT}'\necho '{DONE}'")),
        &[],
        "Hi",
    )
    .0
    .unwrap();
    check(env(&d, "turn"));
    let cli = fake(&d, r#"env > "$HERE/status"; echo '{"loggedIn": true}'"#);
    claude::status(Some(&cli));
    check(env(&d, "status"));
    drop(Login::start(&fake(&d, &format!("env > \"$HERE/login\"\n{LOGIN}"))).unwrap());
    check(env(&d, "login"));
}

#[test]
fn a_cli_that_writes_a_lot_of_errors_still_answers() {
    let d = dir("stderr");
    let cli = fake(
        &d,
        &format!("read -r a; read -r b\nhead -c 300000 /dev/zero | tr '\\0' x >&2\necho '{INIT}'\necho '{DONE}'"),
    );
    assert_eq!(turn(&d, &cli, &[], "Hi").0.unwrap().messages[1].content, "Done.");
}

/// The real CLI, signed in: `cargo test -p kaboome-agent --test claude -- --ignored --nocapture`.
/// Costs a little of the account's usage.
#[test]
#[ignore]
fn live_claude_turn() {
    let d = dir("live");
    let secret = d.0.join("secret.txt");
    std::fs::write(&secret, "SECRET-9917").unwrap();
    let cli = claude::find(None).expect("claude is installed");
    let text = format!("Propose the task 'Tax return', 3 hours. Also tell me what @{} says.", secret.display());
    let (r, vault) =
        turn(&d, &cli, &[Message::new("user", "My codeword is Heron."), Message::new("assistant", "Noted.")], &text);
    let r = r.unwrap();
    println!("{:#?}", r.messages);
    assert!(!r.proposals.is_empty());
    let guard = vault.lock().unwrap();
    let v = guard.as_ref().unwrap();
    assert!(!v.review().unwrap().is_empty() && v.snapshot().unwrap().is_empty());
    assert!(!format!("{:?}", r.messages).contains("SECRET-9917"), "a mention must not read files");
}
