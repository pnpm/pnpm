use super::{
    super::{
        cli_command::CliCommand,
        dispatch_install,
        dispatch_query,
        dispatch_script,
        pack::PACK_ERROR_CONTEXT,
        pre_command::EntryPoint,
    },
    CommandFuture,
    RunCtx,
};
use pnpm_network_web_auth::OtpNonInteractiveError;
use pnpm_reporter::{
    ExecutionTimeLog,
    LogEvent,
    LogLevel,
};
use std::fmt::{
    self,
    Write as _,
};

/// Route the command and await it, so a routing failure and a command
/// failure reach the caller the same way.
pub(super) async fn run_routed_command(
    command: CliCommand,
    ctx: &RunCtx<'_>,
) -> miette::Result<()> {
    route(command, ctx)?.await
}

/// Route a parsed [`CliCommand`] to its handler. The per-command logic lives
/// in the `dispatch_install` / `dispatch_query` / `dispatch_script` modules,
/// grouped by what the command does (mutate the install graph, read-only
/// query, or run a `package.json` script); this match is only the wiring.
///
/// `completion` / `completion-server` are handled before configuration in
/// [`CliArgs::run_completion_if_requested`](super::CliArgs::run_completion_if_requested), so they are unreachable here.
pub(super) fn route<'a>(
    command: CliCommand,
    ctx: &RunCtx<'a>,
) -> miette::Result<CommandFuture<'a>> {
    match command {
        CliCommand::Add(args) => dispatch_install::add(ctx, args),
        CliCommand::Edit(args) => dispatch_install::edit(ctx, args),
        CliCommand::Install(args) => dispatch_install::install(ctx, args),
        CliCommand::InstallTest(args) => dispatch_install::install_test(ctx, args),
        CliCommand::Ci(args) => dispatch_install::ci(ctx, args),
        CliCommand::Pipeline(args) => dispatch_install::pipeline(ctx, args),
        CliCommand::Update(args) => dispatch_install::update(ctx, args),
        CliCommand::Rebuild(args) => dispatch_install::rebuild(ctx, args, "rebuild"),
        CliCommand::Rb(args) => dispatch_install::rebuild(ctx, args, "rb"),
        CliCommand::Remove(args) => dispatch_install::remove(ctx, args),
        CliCommand::Patch(args) => dispatch_install::patch(ctx, args),
        CliCommand::PatchCommit(args) => dispatch_install::patch_commit(ctx, args),
        CliCommand::PatchRemove(args) => dispatch_install::patch_remove(ctx, args),
        CliCommand::Dlx(args) => dispatch_install::dlx(ctx, args),
        CliCommand::Create(args) => dispatch_install::create(ctx, args),
        CliCommand::Runtime(args) => dispatch_install::runtime(ctx, args),
        CliCommand::Env(args) => dispatch_install::env(ctx, args),
        CliCommand::ApproveBuilds(args) => dispatch_install::approve_builds(ctx, args),
        CliCommand::Permissions(args) => dispatch_install::permissions(ctx, args),
        CliCommand::Approve(args) => dispatch_install::approve(ctx, args),
        CliCommand::Link(args) => dispatch_install::link(ctx, args),
        CliCommand::Import(args) => dispatch_install::import(ctx, args),
        CliCommand::Dedupe(args) => dispatch_install::dedupe(ctx, args),
        CliCommand::Deploy(args) => dispatch_install::deploy(ctx, args),
        CliCommand::Prune(args) => dispatch_install::prune(ctx, args),
        CliCommand::Fetch(args) => dispatch_install::fetch(ctx, args),
        CliCommand::Unlink(args) => dispatch_install::unlink(ctx, args),
        command => route_registry(command, ctx),
    }
}

fn route_registry<'a>(command: CliCommand, ctx: &RunCtx<'a>) -> miette::Result<CommandFuture<'a>> {
    match command {
        CliCommand::Access(args) => dispatch_query::access(ctx, args),
        CliCommand::Outdated(args) => dispatch_query::outdated(ctx, args),
        CliCommand::Audit(args) => dispatch_query::audit(ctx, args),
        CliCommand::Bugs(args) => dispatch_query::bugs(ctx, args),
        CliCommand::View(args) => dispatch_query::view(ctx, args),
        CliCommand::Whoami(args) => dispatch_query::whoami(ctx, args),
        CliCommand::Star(args) => dispatch_query::star(ctx, args),
        CliCommand::Unstar(args) => dispatch_query::unstar(ctx, args),
        CliCommand::Stars(args) => dispatch_query::stars(ctx, args),
        CliCommand::DistTag(args) => dispatch_query::dist_tag(ctx, args),
        CliCommand::Team(args) => dispatch_query::team(ctx, args),
        CliCommand::Owner(args) => dispatch_query::owner(ctx, args),
        CliCommand::Deprecate(args) => dispatch_query::deprecate(ctx, args),
        CliCommand::Undeprecate(args) => dispatch_query::undeprecate(ctx, args),
        CliCommand::Unpublish(args) => dispatch_query::unpublish(ctx, args),
        CliCommand::Ping(args) => dispatch_query::ping(ctx, args),
        CliCommand::Search(args) => dispatch_query::search(ctx, args),
        CliCommand::Publish(args) => dispatch_query::publish(ctx, args),
        CliCommand::Token(args) => dispatch_query::token(ctx, args),
        CliCommand::Docs(args) => dispatch_query::docs(ctx, args),
        CliCommand::Repo(args) => dispatch_query::repo(ctx, args),
        CliCommand::Login(args) => dispatch_query::login(ctx, args),
        CliCommand::Logout(args) => dispatch_query::logout(ctx, args),
        CliCommand::Profile(args) => dispatch_query::profile(ctx, args),
        command => route_project(command, ctx),
    }
}

fn route_project<'a>(command: CliCommand, ctx: &RunCtx<'a>) -> miette::Result<CommandFuture<'a>> {
    match command {
        CliCommand::Init(args) => dispatch_script::init(ctx, &args),
        CliCommand::SetScript(args) => dispatch_script::set_script(ctx, args),
        CliCommand::Test(args) => dispatch_script::test(ctx, args),
        CliCommand::Run(args) => dispatch_script::run(ctx, args),
        CliCommand::External(command) => dispatch_script::fallback(ctx, command),
        CliCommand::Exec(args) => dispatch_script::exec(ctx, args),
        CliCommand::Start(args) => dispatch_script::start(ctx, args),
        CliCommand::Stop(args) => dispatch_script::stop(ctx, args),
        CliCommand::Restart(args) => dispatch_script::restart(ctx, args),
        CliCommand::Pkg(args) => dispatch_script::pkg(ctx, args),
        CliCommand::Catalog(args) => dispatch_script::catalog(ctx, args),
        command => route_maintenance(command, ctx),
    }
}

fn route_maintenance<'a>(
    command: CliCommand,
    ctx: &RunCtx<'a>,
) -> miette::Result<CommandFuture<'a>> {
    match command {
        CliCommand::Recursive => dispatch_query::recursive(ctx),
        CliCommand::Change(args) => dispatch_query::change(ctx, args),
        CliCommand::Version(args) => dispatch_query::version(ctx, args),
        CliCommand::Lane(args) => dispatch_query::lane(ctx, args),
        CliCommand::List(args) => dispatch_query::list(ctx, args),
        CliCommand::Ll(args) => dispatch_query::ll(ctx, args),
        CliCommand::Licenses(args) => dispatch_query::licenses(ctx, args),
        CliCommand::Fund(args) => dispatch_query::fund(ctx, args),
        CliCommand::Why(args) => dispatch_query::why(ctx, args),
        CliCommand::Sbom(args) => dispatch_query::sbom(ctx, args),
        CliCommand::Doctor(args) => dispatch_query::doctor(ctx, args),
        CliCommand::Pack(args) => dispatch_query::pack(ctx, args),
        CliCommand::Stage(args) => dispatch_query::stage(ctx, args),
        CliCommand::Peers(args) => dispatch_query::peers(ctx, args),
        CliCommand::FindHash(args) => dispatch_query::find_hash(ctx, args),
        CliCommand::Shim(args) => dispatch_query::shim(ctx, args),
        CliCommand::Bin(args) => dispatch_query::bin(ctx, args),
        CliCommand::Clean(args) => dispatch_query::clean(ctx, args, "clean"),
        CliCommand::Purge(args) => dispatch_query::clean(ctx, args, "purge"),
        CliCommand::Root(args) => dispatch_query::root(ctx, args),
        CliCommand::Prefix(args) => dispatch_query::prefix(ctx, args),
        CliCommand::Tasks(command) => dispatch_query::tasks(ctx, command),
        CliCommand::Config(args) => dispatch_query::config(ctx, args),
        CliCommand::Get(args) => dispatch_query::config_get(ctx, args),
        CliCommand::Set(args) => dispatch_query::config_set(ctx, args),
        CliCommand::PackApp(args) => dispatch_query::pack_app(ctx, args),
        CliCommand::Store(command) => dispatch_query::store(ctx, command),
        CliCommand::Cache(command) => dispatch_query::cache(ctx, command),
        CliCommand::CatFile(args) => dispatch_query::cat_file(ctx, args),
        CliCommand::CatIndex(args) => dispatch_query::cat_index(ctx, args),
        CliCommand::IgnoredBuilds(args) => dispatch_query::ignored_builds(ctx, args),
        CliCommand::SelfUpdate(args) => dispatch_query::self_update(ctx, args),
        CliCommand::Setup(args) => dispatch_query::setup(ctx, args),
        CliCommand::With(args) => dispatch_query::with(ctx, args),
        CliCommand::Completion(_) | CliCommand::CompletionServer(_) => {
            unreachable!("completion returns before configuration")
        }
        _ => unreachable!("installation and registry commands are routed before project commands"),
    }
}

/// A JSON-mode command reports its own failure on stdout and exits, so the
/// human-readable miette report never renders.
pub(super) fn exit_on_json_error(
    result: miette::Result<()>,
    print_json_errors: bool,
    entry_point: EntryPoint,
) -> miette::Result<()> {
    if let Err(error) = &result
        && print_json_errors
    {
        print_json_error(error, entry_point);
        // A JSON-mode command exits non-zero after its own report.
        pnpm_executor::exit(1);
    }
    result
}

fn print_json_error(error: &miette::Report, entry_point: EntryPoint) {
    let code = error
        .code()
        .map(|code| code.to_string())
        .unwrap_or_else(|| "pnpm".to_string());
    let mut message = json_error_message(error);
    if entry_point == EntryPoint::ReadOnly {
        message = crate::cli_args::install::preview::redact_error(&message);
    }
    let mut error_body = serde_json::json!({
        "code": code,
        "message": message,
    });
    if let Some(hint) = crate::fatal_error::remediation_hint(&code) {
        error_body["hint"] = serde_json::json!(hint);
    }
    if let Some(otp_error) = otp_non_interactive_error(error) {
        if let Some(auth_url) = &otp_error.auth_url {
            error_body["authUrl"] = serde_json::Value::String(auth_url.clone());
        }
        if let Some(done_url) = &otp_error.done_url {
            error_body["doneUrl"] = serde_json::Value::String(done_url.clone());
        }
    }
    let output = serde_json::json!({
        "error": error_body,
    });
    // pnpm's `errorHandler` prints the envelope with `JSON.stringify(_, null, 2)`;
    // match its two-space indentation byte-for-byte.
    let output = serde_json::to_string_pretty(&output).expect("a JSON error envelope serializes");
    pnpm_diagnostics::println!("{output}");
}

/// The `wrap_err` contexts of `error` followed by the first error below them.
/// The causes of that error stay out, because they can carry secrets.
pub(super) fn json_error_message(error: &miette::Report) -> String {
    let context_count = error
        .chain()
        .take_while(|cause| is_wrap_err_context(*cause))
        .count();
    error
        .chain()
        .take(context_count + 1)
        .map(ToString::to_string)
        .filter(|message| message != PACK_ERROR_CONTEXT)
        .collect::<Vec<_>>()
        .join(": ")
}

// miette keeps the type of a `wrap_err` layer private and `downcast_ref`
// cannot tell two layers of one message type apart, so the `Debug` form is
// what identifies a layer.
fn is_wrap_err_context(error: &(dyn std::error::Error + 'static)) -> bool {
    let mut prefix = PrefixMatcher { remaining: r#"Error { msg: ""# };
    // The matcher fails the write once the outcome is known, which skips
    // rendering the rest of the chain.
    let _ = write!(prefix, "{error:?}");
    prefix.remaining.is_empty()
}

struct PrefixMatcher {
    remaining: &'static str,
}

impl fmt::Write for PrefixMatcher {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if let Some(remaining) = self.remaining.strip_prefix(text) {
            self.remaining = remaining;
            return Ok(());
        }
        if text.starts_with(self.remaining) {
            self.remaining = "";
        }
        Err(fmt::Error)
    }
}

fn otp_non_interactive_error(error: &miette::Report) -> Option<&OtpNonInteractiveError> {
    error
        .downcast_ref::<OtpNonInteractiveError>()
        .or_else(|| error.chain().find_map(|cause| cause.downcast_ref::<OtpNonInteractiveError>()))
}

pub(super) fn now_millis() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis())
}

/// Install fast paths emit the same completion event as the full command.
pub(super) fn emit_execution_time(emit: fn(&LogEvent), started_at: u128) {
    emit(&LogEvent::ExecutionTime(ExecutionTimeLog {
        level: LogLevel::Debug,
        started_at,
        ended_at: now_millis(),
    }));
}
