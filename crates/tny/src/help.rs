//! Scoped help for the CLI's flat, interleavable options and command words.
use crate::config::Args;
use clap::{Command as ClapCommand, CommandFactory, Parser, arg, error::ErrorKind};

pub fn parse() -> Args {
    Args::try_parse().unwrap_or_else(|error| {
        // Let Clap distinguish a help request from literal text after "--".
        // Only help needs the command tree. Normal invocations retain one
        // option namespace, including conflicts and repeated values.
        if error.kind() == ErrorKind::DisplayHelp {
            root().get_matches();
        }
        error.exit()
    })
}

const PROVIDER: &[&str] = &["provider", "wire_api", "base_url"];
const WORKSPACE: &[&str] = &["remote", "remote_cwd"];
const TURN: &[&str] = &[
    "model",
    "effort",
    "max_steps",
    "context_window",
    "permission_mode",
];
const SESSION: &[&str] = &["continue_session", "resume", "agent", "ephemeral", "attach"];
const SOURCE: &[&str] = &["continue_session", "resume", "agent"];
const SCOPE: &[&str] = &["project", "global"];

// Keep even hidden options parseable at every level, so an option value
// that happens to name a command never selects that command's help.
fn page(name: &'static str, about: &'static str, groups: &[&[&str]]) -> ClapCommand {
    let parser = Args::command();
    let options = parser
        .get_arguments()
        .filter(|arg| !arg.is_positional())
        .map(|arg| {
            let id = arg.get_id().as_str();
            let visible = id == "cwd" || groups.iter().any(|group| group.contains(&id));
            arg.clone().hide(!visible)
        });
    ClapCommand::new(name)
        .about(about)
        .args_override_self(true)
        .disable_help_subcommand(true)
        .args(options)
}

fn root() -> ClapCommand {
    Args::command()
        .bin_name("tny")
        .mut_arg("words", |arg| arg.hide(true))
        .disable_help_subcommand(true)
        .after_help("In Tiny   @ files   $ skills   / commands   ctrl-t agents   ctrl-r voice   ctrl-f fullscreen")
        .subcommands([
            page("ask", "Run one turn with a prompt from arguments or stdin", &[PROVIDER, WORKSPACE, TURN, SESSION, &["json", "ui", "background", "witnesses"]])
                .arg(arg!([PROMPT] ... "Prompt text, read from stdin when omitted"))
                .after_help("For native UI events, use tny ask --ui [--resume ID] < PROMPT_FILE\nFor repairs, use --background --witness 'CHECK' and inspect tny jobs show ID. At least one check must fail on the original tree. Each runs twice in fresh copies."),
            page("mcp", "Serve Tiny over stdio or HTTP, or manage external MCP servers", &[PROVIDER, WORKSPACE, TURN, &["http", "host", "port", "agent", "ephemeral"]])
                .subcommand(mcp_install())
                .subcommands(mcp_actions())
                .after_help("tny mcp --http listens at http://127.0.0.1:8080/mcp by default. Set TNY_MCP_TOKEN to require bearer authentication."),
            page("voice", "Start a voice conversation", &[PROVIDER, WORKSPACE, TURN, SESSION, &["pcm", "voice_model"]]),
            page("login", "Sign in to ChatGPT or reconnect an account", &[PROVIDER, &["new", "device", "no_browser"]])
                .arg(arg!([NAME] "Account name")),
            page("logout", "Sign out of the active ChatGPT account", &[&["forget"]]),
            page("status", "Show which credentials the provider will use", &[PROVIDER]),
            page("models", "List models available from the provider", &[PROVIDER]),
            page("sessions", "List saved conversations in this workspace", &[WORKSPACE, &["json"]])
                .mut_arg("json", |arg| arg.help("Print session IDs as a JSON array"))
                .subcommand(
                    page("remove", "Delete a saved conversation that nothing is using", &[WORKSPACE])
                        .arg(arg!(<ID> "Whole session ID")),
                ),
            page("session", "Print a saved conversation as JSON", &[WORKSPACE])
                .arg(arg!(<ID> "Session ID")),
            agents("agent"),
            agents("harness").hide(true),
            page("delegate", "Give a task to a saved agent", &[PROVIDER, WORKSPACE, TURN, &["background", "witnesses", "json", "ephemeral"]])
                .arg(arg!(<NAME> "Agent name"))
                .arg(arg!(<TEXT> ... "Task to perform")),
            jobs(),
            goals(),
            page("rex", "Print the Rex extension", &[])
                .subcommand(page("install", "Add the Tiny extension to Rex's init.lua", &[])),
            page("__worker", "Run a background job attempt", &[PROVIDER, TURN])
                .hide(true)
                .arg(arg!(<ID> "Job ID"))
                .arg(arg!(<ATTEMPT> "Attempt number")),
        ])
}

fn mcp_install() -> ClapCommand {
    page(
        "install",
        "Register Tiny as an MCP server in another agent",
        &[&["agent", "dry_run"]],
    )
    // Here --cwd is an option for the server.
    .mut_arg("cwd", |arg| arg.hide(true))
    .mut_arg("agent", |arg| {
        arg.value_name("pi|claude|codex")
            .help("Agent to register with")
    })
    .arg(arg!([SERVER_OPTIONS] ... "Options for the server's tny mcp command").last(true))
    .after_help(
        "For example, tny mcp install --agent claude -- --permission-mode ask\n\n\
        With codex, even --dry-run asks Codex for its server list. Codex may then update its own working files and contact its servers.",
    )
}

fn mcp_actions() -> Vec<ClapCommand> {
    let scope = &["project", "global", "scope"][..];
    let output = &["json"][..];
    let server = || arg!(<SERVER> "Configured server name");
    let operation = |name, about| page(name, about, &[scope, output]).arg(server());
    vec![
        page("add", "Register a stdio command or Streamable HTTP endpoint", &[scope, &["url","transport","env","header","bearer","client_id","issuer","client_secret_env","scopes","callback_port"]])
            .arg(arg!(<NAME> "Unique server name"))
            .arg(arg!([COMMAND] ... "URL or -- COMMAND [ARGS...]"))
            .after_help("tny mcp add local -- npx -y example-server\ntny mcp add docs --url https://example.com/mcp"),
        page("list", "List server names, sources and trust without connecting", &[scope,output]),
        operation("remove", "Remove one server and its local credentials"),
        operation("trust", "Approve this exact project server definition"),
        operation("untrust", "Revoke approval and local credentials"),
        page("login", "Authorize an HTTP server in your browser", &[scope, &["no_browser","scopes","callback_port"]]).arg(server()),
        operation("logout", "Forget the local OAuth credentials"),
        operation("tools", "List tools and input schemas"),
        operation("call", "Call one tool").arg(arg!(<TOOL>)).arg(arg!([JSON] "JSON object, or - for stdin")),
        operation("resources", "List resources"),
        operation("templates", "List resource templates"),
        operation("read", "Read a resource").arg(arg!(<URI>)),
        operation("prompts", "List prompts"),
        operation("prompt", "Get a prompt without submitting it").arg(arg!(<PROMPT>)).arg(arg!([JSON] "JSON object, or - for stdin")),
    ]
}

fn agents(name: &'static str) -> ClapCommand {
    page(
        name,
        "Manage reusable agents (defaults to show)",
        &[WORKSPACE, SOURCE, SCOPE],
    )
    .subcommands([
        page("list", "List available agents", &[]),
        page(
            "show",
            "Print a named agent or the selected controller",
            &[WORKSPACE, SOURCE],
        )
        .arg(arg!([NAME] "Agent name")),
        page(
            "save",
            "Save a controller from --continue, --resume ID or --agent NAME|FILE",
            &[WORKSPACE, SOURCE, SCOPE],
        )
        .arg(arg!(<NAME> "Use global to set the default for new sessions")),
        page("define", "Create an agent from instructions", &[SCOPE])
            .arg(arg!(<NAME> "Use global to set the default for new sessions"))
            .arg(arg!(<TEXT> ... "Instructions for the agent")),
        page("sync", "Copy a global agent into this project", &[]).arg(arg!(<NAME> "Agent name")),
        page("extend", "Add project instructions to a synced agent", &[])
            .arg(arg!(<NAME> "Agent name"))
            .arg(arg!(<TEXT> ... "Project instructions")),
    ])
}

fn jobs() -> ClapCommand {
    page(
        "jobs",
        "Manage background jobs (defaults to list)",
        &[WORKSPACE, PROVIDER, TURN],
    )
    .subcommands([
        page("list", "List background jobs as JSON", &[WORKSPACE]),
        page(
            "show",
            "Show the task and current job status as JSON",
            &[WORKSPACE],
        )
        .arg(arg!(<ID> "Job ID")),
        page(
            "retry",
            "Retry a failed or interrupted job in a fresh workspace",
            &[PROVIDER, TURN],
        )
        .arg(arg!(<ID> "Job ID")),
        page(
            "proof",
            "Compare witness results across repair proposals",
            &[WORKSPACE],
        )
        .arg(arg!(<ID> "Job ID")),
        page("diff", "Print the patch produced by a job", &[WORKSPACE]).arg(arg!(<ID> "Job ID")),
        page(
            "apply",
            "Apply a job's changes to the workspace",
            &[WORKSPACE],
        )
        .arg(arg!(<ID> "Job ID")),
        page(
            "revert",
            "Restore files changed by an applied job",
            &[WORKSPACE],
        )
        .arg(arg!(<ID> "Job ID")),
        page(
            "remove",
            "Delete a finished job. Applied changes stay and Tiny can no longer revert them",
            &[WORKSPACE],
        )
        .arg(arg!(<ID> "Job ID")),
    ])
}

fn goals() -> ClapCommand {
    let supervise: &[&[&str]] = &[
        WORKSPACE,
        PROVIDER,
        TURN,
        &["agent", "goal_activity", "json"],
    ];
    let submit: &[&[&str]] = &[WORKSPACE, &["model", "effort", "permission_mode", "json"]];
    let inspect: &[&[&str]] = &[WORKSPACE, &["json"]];
    let goal = |name, about, groups: &[&[&str]]| {
        page(name, about, groups).mut_arg("json", |arg| arg.help("Print goal results as JSON"))
    };
    goal(
        "goals",
        "Manage persistent goals (defaults to list)",
        supervise,
    )
    .subcommands([
        goal("add", "Queue a one-time goal", submit).arg(arg!(<TEXT> ... "Goal to accomplish")),
        goal("every", "Schedule a recurring goal", submit)
            .arg(arg!(<SECONDS> "Interval from 60 seconds to 365 days"))
            .arg(arg!(<TEXT> ... "Goal to accomplish")),
        goal("list", "List goals and their progress", inspect),
        goal("show", "Show goal details and evidence", inspect).arg(arg!(<ID> "Goal ID")),
        goal("cancel", "Cancel a goal and request interruption", inspect).arg(arg!(<ID> "Goal ID")),
        goal(
            "resume",
            "Resume a blocked goal with new instructions",
            &[WORKSPACE, &["permission_mode", "json"]],
        )
        .arg(arg!(<ID> "Goal ID"))
        .arg(arg!(<GUIDANCE> ... "Instructions for the next attempt")),
        goal(
            "serve",
            "Continuously supervise goals in this workspace",
            supervise,
        )
        .arg(arg!([SOCKET] "Local socket path for the goals API")),
        goal(
            "run",
            "Run one cycle for each goal due at startup",
            supervise,
        ),
        page(
            "api",
            "Exchange JSON lines over stdin and stdout",
            &[WORKSPACE, &["permission_mode"]],
        ),
        goal("memory", "List pending and saved goal memories", inspect),
        goal("keep", "Save a proposed goal memory", inspect).arg(arg!(<ID> "Memory ID")),
        goal("forget", "Remove a goal memory", inspect).arg(arg!(<ID> "Memory ID")),
        goal("eval", "Show recent goal reviews and comparisons", inspect),
    ])
}
