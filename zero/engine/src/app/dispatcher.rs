use crate::app::context::AppContext;
use crate::capabilities::Capability;
use crate::cli::commands::{
    AlignCommand, AnomalyCommand, AuditCommand, AutobiographyCommand, AutonomyCommand,
    BootstrapCommand, CheckpointCommand, Command, DaemonCommand, DbCommand, DecisionCommand,
    DelegateCommand, DeployCommand, DepsCommand, DocsCommand, DoctorCommand, EnginesCommand,
    EventsCommand, EvolutionCommand, FridayArchCommand, FridayCommand, GenealogyCommand,
    GitCommand, GoalsCommand, IntegrityCommand, IntentCommand, JournalCommand, KnowledgeCommand,
    LedgerCommand, NotifyCommand, PlanCommand, PluginCommand, PredictCommand, PrioritizeCommand,
    ProfileCommand, ReactCommand, RegistryCommand, ReleaseCommand, SandboxCommand, SecurityCommand,
    SelfCommand, SimulateCommand, StrategyCommand, StressCommand, SynthesizeCommand, TraceCommand,
    TradeoffCommand, ValuesCommand, WeightCommand, WhyCommand, WorkspaceCommand,
};
use crate::errors::CoreResult;
use colored::*;

/// INT-368: Friday is optional. A Friday step runs after the Core step it follows has
/// finished, and a panic inside it is caught, so it never changes a Core result or the
/// exit code. Its own errors are already ignored at each call.
fn optional_friday(step: impl FnOnce()) {
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(step));
}

pub fn dispatch(cmd: Command, ctx: &AppContext) -> CoreResult<()> {
    match cmd {
        Command::Status => {
            // INT-375: Core's report first and complete. Friday's lines, and the reasoning
            // that feeds them, run after it inside optional_friday.
            crate::domains::status::run(ctx)?;
            optional_friday(|| crate::domains::friday::status_section(ctx));
            Ok(())
        }
        Command::Fingerprint(c) => crate::domains::fingerprint::run(c),
        Command::Version => {
            let intel_ver: String = ctx.runtime.db.query_row(
                "SELECT value FROM domain_state WHERE domain = 'core' AND key = 'intelligence_version'",
                [], |r| r.get(0)
            ).unwrap_or_else(|_| "v18".to_string());
            let intel_name: String = ctx.runtime.db.query_row(
                "SELECT value FROM domain_state WHERE domain = 'core' AND key = 'intelligence_name'",
                [], |r| r.get(0)
            ).unwrap_or_else(|_| "Synthesis Engine".to_string());
            println!(
                "{} {}  ·  intelligence {} ({})",
                "core".bright_cyan().bold(),
                env!("CARGO_PKG_VERSION").dimmed(),
                intel_ver.bright_green(),
                intel_name.dimmed()
            );
            // INT-310: extended version info
            let fact_count: i64 = ctx
                .runtime
                .db
                .query_row("SELECT COUNT(*) FROM friday_knowledge", [], |r| r.get(0))
                .unwrap_or(0);
            let pattern_count: i64 = ctx
                .runtime
                .db
                .query_row("SELECT COUNT(*) FROM friday_patterns", [], |r| r.get(0))
                .unwrap_or(0);
            // INT-247: the version has ONE owner, meta/VERSION, read through paths::read_version().
            // This used to query a domain_state key that state.db has never held, so every run
            // printed an invented 13.0.0. An unreadable version prints ?, never a number.
            let version = zero_core::paths::read_version().unwrap_or_else(|| "?".to_string());
            println!("  {} {}", "Project 0:".dimmed(), version.bright_cyan());
            println!(
                "  {} {} facts · {} patterns",
                "Friday:".dimmed(),
                fact_count,
                pattern_count
            );
            println!("{}", "0-Core -- single orchestrator binary".dimmed());
            Ok(())
        }

        Command::Plugin(cmd) => match cmd {
            PluginCommand::List => crate::domains::plugins::list(ctx),
            PluginCommand::Add { name } => crate::domains::plugins::add(ctx, &name),
            PluginCommand::Remove { name } => crate::domains::plugins::remove(ctx, &name),
            PluginCommand::Status { name } => crate::domains::plugins::status(ctx, &name),
        },
        Command::Doctor(c) => {
            ctx.capabilities.require(
                "doctor",
                &[
                    Capability::OrchestratorAccess,
                    Capability::FilesystemReadHome,
                ],
            )?;
            match c {
                DoctorCommand::Run { preflight } => {
                    // INT-368: health, the report, the cache and the event are decided and
                    // written first; Friday's section follows and cannot change them.
                    let checks = crate::domains::doctor::run(ctx, preflight)?;
                    optional_friday(|| {
                        crate::domains::friday::after_doctor::after_doctor(ctx, &checks)
                    });
                    Ok(())
                }
                DoctorCommand::Aliases { subcmd } => {
                    crate::domains::doctor::aliases(ctx, subcmd.as_deref())
                }
                DoctorCommand::Entropy {
                    baseline,
                    trends,
                    json,
                } => crate::domains::doctor::entropy(ctx, baseline, trends, json),
                DoctorCommand::Bins { subcmd } => {
                    crate::domains::doctor::bins(ctx, subcmd.as_deref())
                }
                DoctorCommand::Trend => crate::domains::doctor::trend(ctx),
                DoctorCommand::Forecast => crate::domains::doctor::forecast(ctx),
                DoctorCommand::Rebuild => crate::domains::doctor::rebuild(ctx),
                DoctorCommand::Quick => crate::domains::doctor::run_quick(ctx),
                DoctorCommand::History => crate::domains::doctor::run_history(ctx),
                DoctorCommand::Check { id } => crate::domains::doctor::check(ctx, &id),
            }
        }

        Command::Zone {
            icon,
            label,
            json,
            health,
        } => {
            ctx.capabilities
                .require("zone", &[Capability::FilesystemReadHome])?;
            crate::domains::zone::run(ctx, icon, label, json, health)
        }

        Command::Intent(c) => {
            ctx.capabilities
                .require("intent", &[Capability::FilesystemReadHome])?;
            match c {
                IntentCommand::List {
                    planned,
                    active,
                    complete,
                    all,
                    cancelled,
                    json,
                } => crate::domains::intent::list(
                    ctx, planned, active, complete, all, cancelled, json,
                ),
                IntentCommand::Show { id, json } => crate::domains::intent::show(ctx, &id, json),
                IntentCommand::Panel => crate::domains::intent::panel::panel(),
                IntentCommand::Search { term } => crate::domains::intent::search(ctx, &term),
                IntentCommand::Stats => crate::domains::intent::stats(ctx),
                IntentCommand::Validate => crate::domains::intent::validate(ctx),
                IntentCommand::Focus { id } => crate::domains::intent::focus(ctx, &id),
                IntentCommand::Unfocus => crate::domains::intent::unfocus(ctx),
                IntentCommand::FocusStatus => crate::domains::intent::focus_status(ctx),
                IntentCommand::Drift => crate::domains::intent::drift(ctx),
                IntentCommand::Start { id } => crate::domains::intent::start(ctx, &id),
                IntentCommand::Complete {
                    id,
                    bump,
                    skip_bumps,
                } => {
                    let completed = crate::domains::intent::complete_intent(
                        ctx,
                        &id,
                        &crate::domains::intent::BumpFlags {
                            bumps: bump,
                            skip_rest: skip_bumps,
                        },
                    )?;
                    // INT-217's line on cicomplete, after the close (INT-368).
                    if let Some(title) = completed {
                        optional_friday(|| {
                            let _ = crate::domains::friday::speak_on_complete(ctx, &title);
                        });
                    }
                    Ok(())
                }
                IntentCommand::Add {
                    smart,
                    category,
                    title,
                    status,
                    tags,
                } => crate::domains::intent::add(
                    ctx,
                    &crate::domains::intent::AddFlags {
                        smart,
                        category,
                        title,
                        status,
                        tags,
                    },
                ),
                IntentCommand::Note { plan, commit } => crate::domains::intent::note(
                    std::path::Path::new(&ctx.core_root),
                    std::path::Path::new(&plan),
                    commit.as_deref(),
                )
                .map(|_| ()),
                IntentCommand::New {
                    category,
                    template,
                    title,
                } => crate::domains::intent::new_intent(ctx, &category, &template, &title),
                IntentCommand::Timeline => crate::domains::intent::timeline(ctx),
                IntentCommand::Deps { id, critical_path } => {
                    if critical_path {
                        crate::domains::intent::deps_critical_path(ctx)
                    } else {
                        let id_str = id.as_deref().unwrap_or("");
                        crate::domains::intent::deps(ctx, id_str)
                    }
                }
                IntentCommand::Burndown => crate::domains::intent::burndown(ctx),
                IntentCommand::Velocity => crate::domains::intent::velocity(ctx),
                IntentCommand::Branch { id } => crate::domains::intent::branch(ctx, &id),
                IntentCommand::Edit { id } => crate::domains::intent::edit(ctx, &id),
                IntentCommand::Health { stale } => crate::domains::intent::health(ctx, stale),
                IntentCommand::Predict { id } => {
                    crate::domains::intent::predict_completion(ctx, &id)
                }
                IntentCommand::AutoLink { id } => crate::domains::intent::auto_link(ctx, &id),
                IntentCommand::Story { id } => crate::domains::intent::story(ctx, &id),
                IntentCommand::Gates { id, unmet, none } => {
                    crate::domains::intent::gates_query(ctx, id.as_deref(), unmet, none)
                }
                IntentCommand::Blocked => crate::domains::intent::blocked(ctx),
                IntentCommand::Next => crate::domains::intent::next_intent(ctx),
                IntentCommand::Brief => crate::domains::intent::brief(ctx),
                IntentCommand::Graph => crate::domains::intent::graph(ctx),
                IntentCommand::Defer { id, reason } => {
                    crate::domains::intent::defer_intent(ctx, &id, &reason)
                }
                IntentCommand::Cancel { id, reason } => {
                    crate::domains::intent::cancel_intent(ctx, &id, &reason)
                }
                IntentCommand::Park { id, reason } => {
                    crate::domains::intent::park_intent(ctx, &id, &reason).map(|report| {
                        crate::domains::intent::print_park(&id, &reason, &report);
                    })
                }
                IntentCommand::Override { id, reason } => {
                    crate::domains::intent::override_intent(ctx, &id, &reason)
                }
                IntentCommand::Find {
                    what,
                    at,
                    by,
                    severity,
                } => crate::domains::intent::findings::find(
                    ctx,
                    &what,
                    at.as_deref(),
                    by.as_deref(),
                    severity.as_deref(),
                ),
                IntentCommand::Trace { target } => {
                    crate::domains::intent::trace::trace(ctx, &target)
                }
                IntentCommand::Seals { n, intent } => {
                    crate::domains::intent::trace::seals(ctx, &n, intent.as_deref())
                }
                IntentCommand::SealsCheck { range } => {
                    crate::domains::intent::trace::seals_check(ctx, &range)
                }
            }
        }

        Command::Findings => {
            ctx.capabilities.require(
                "intent",
                &[Capability::FilesystemReadHome, Capability::SpawnProcess],
            )?;
            crate::domains::intent::findings_tui::run(ctx)
        }
        Command::Bug(c) => {
            ctx.capabilities
                .require("intent", &[Capability::FilesystemReadHome])?;
            match c {
                crate::cli::commands::BugCommand::Dashboard => {
                    crate::domains::intent::bug::dashboard(ctx)
                }
                crate::cli::commands::BugCommand::Welcome => {
                    crate::domains::intent::bug::welcome(ctx)
                }
                crate::cli::commands::BugCommand::List {
                    state,
                    severity,
                    all,
                } => crate::domains::intent::bug::list(
                    ctx,
                    state.as_deref(),
                    severity.as_deref(),
                    all,
                ),
                crate::cli::commands::BugCommand::Show { id } => {
                    crate::domains::intent::bug::show(ctx, &id)
                }
                crate::cli::commands::BugCommand::Check => {
                    crate::domains::intent::bug::check_ledger(ctx)
                }
                crate::cli::commands::BugCommand::Rate { id, level, apply } => {
                    crate::domains::intent::bug::rate_ledger(ctx, &id, &level, &apply)
                }
                crate::cli::commands::BugCommand::Promote { id, apply } => {
                    ctx.capabilities.require(
                        "intent",
                        &[
                            Capability::FilesystemReadHome,
                            Capability::FilesystemWriteHome,
                        ],
                    )?;
                    crate::domains::intent::bug::promote_ledger(ctx, &id, &apply)
                }
            }
        }

        Command::Profile(c) => {
            ctx.capabilities.require(
                "profile",
                &[
                    Capability::FilesystemReadHome,
                    Capability::FilesystemWriteHome,
                ],
            )?;
            match c {
                ProfileCommand::List => crate::domains::profile::list(ctx),
                ProfileCommand::Status => crate::domains::profile::status(ctx),
                ProfileCommand::Switch { name } => crate::domains::profile::switch(ctx, &name),
                ProfileCommand::History => crate::domains::profile::history(),
                ProfileCommand::Health => crate::domains::profile::health(ctx),
            }
        }

        Command::Security(c) => {
            ctx.capabilities.require(
                "security",
                &[
                    Capability::OrchestratorAccess,
                    Capability::FilesystemReadHome,
                    Capability::NetworkQuery,
                ],
            )?;
            match c {
                SecurityCommand::Scan => crate::domains::security::scan(ctx),
                SecurityCommand::Report { all } => crate::domains::security::report(ctx, all),
                SecurityCommand::Show { id } => crate::domains::security::show(ctx, &id),
                SecurityCommand::History => crate::domains::security::history(ctx),
                SecurityCommand::Debt => crate::domains::security::debt(ctx),
                SecurityCommand::Trend => crate::domains::security::trend(ctx),
                SecurityCommand::Advise => crate::domains::security::advise(ctx),
                SecurityCommand::Simulate { patch } => {
                    crate::domains::security::simulate(ctx, &patch)
                }
            }
        }

        Command::Sandbox(c) => {
            ctx.capabilities.require(
                "sandbox",
                &[
                    Capability::FilesystemReadHome,
                    Capability::FilesystemWriteHome,
                    Capability::SpawnProcess,
                ],
            )?;
            match c {
                SandboxCommand::Run { args } => crate::domains::sandbox::run(ctx, &args),
                SandboxCommand::Diff => crate::domains::sandbox::diff(ctx),
                SandboxCommand::Status => crate::domains::sandbox::status(ctx),
                SandboxCommand::Clear => crate::domains::sandbox::clear(ctx),
                SandboxCommand::Snapshot { target, name } => {
                    crate::domains::sandbox::snapshot(ctx, &target, &name)
                }
                SandboxCommand::Restore { name } => crate::domains::sandbox::restore(ctx, &name),
                SandboxCommand::Snapshots => crate::domains::sandbox::snapshots(ctx),
            }
        }

        Command::Fetch { health_check } => {
            ctx.capabilities.require(
                "fetch",
                &[Capability::FilesystemReadHome, Capability::NetworkQuery],
            )?;
            crate::domains::fetch::run(ctx, health_check)
        }

        Command::Git(c) => {
            ctx.capabilities.require(
                "git",
                &[Capability::FilesystemReadHome, Capability::SpawnProcess],
            )?;
            match c {
                GitCommand::Status => crate::domains::git::status(ctx),
                GitCommand::Risk => crate::domains::git::risk(ctx),
                GitCommand::Log { n } => crate::domains::git::log_cmd(ctx, n),
                GitCommand::Verify => crate::domains::git::verify(ctx),
                GitCommand::Delegate { subcmd, args } => {
                    crate::domains::git::delegate(&subcmd, &args)
                }
            }
        }

        Command::Workspace(c) => {
            ctx.capabilities
                .require("workspace", &[Capability::FilesystemReadHome])?;
            match c {
                WorkspaceCommand::Recent {
                    range,
                    limit,
                    full_paths,
                } => crate::domains::workspace::recent(ctx, &range, limit, full_paths),
            }
        }

        Command::Release(c) => {
            ctx.capabilities.require(
                "release",
                &[
                    Capability::FilesystemReadHome,
                    Capability::FilesystemWriteHome,
                    Capability::SpawnProcess,
                ],
            )?;
            match c {
                ReleaseCommand::Get { package } => {
                    crate::domains::release::get_version(ctx, package.as_deref())
                }
            }
        }

        Command::Notify(c) => {
            ctx.capabilities
                .require("notify", &[Capability::SpawnProcess])?;
            match c {
                NotifyCommand::Send {
                    summary,
                    body,
                    urgency,
                } => crate::domains::notify::send(ctx, &summary, body.as_deref(), &urgency),
                NotifyCommand::Status => crate::domains::notify::status(ctx),
            }
        }

        Command::Lock { health_check } => {
            ctx.capabilities.require("lock", &[Capability::ControlWM])?;
            if health_check {
                crate::domains::lock::health(ctx)
            } else {
                crate::domains::lock::lock(ctx)
            }
        }

        Command::Weight(c) => match c {
            WeightCommand::List => crate::domains::weight_engine::list(ctx),
            WeightCommand::Top => crate::domains::weight_engine::top(ctx),
            WeightCommand::Compute => crate::domains::weight_engine::compute(ctx),
            WeightCommand::Explain { id } => crate::domains::weight_engine::explain(ctx, &id),
            WeightCommand::Calibrate { id, outcome } => {
                crate::domains::weight_engine::calibrate(ctx, &id, &outcome)
            }
        },
        Command::Daemon(c) => match c {
            DaemonCommand::Status => crate::domains::daemon::status(ctx),
            DaemonCommand::Context => crate::domains::daemon::context(ctx),
            DaemonCommand::Signals { limit } => crate::domains::daemon::signals(ctx, limit),
            DaemonCommand::Neovim { file_path } => crate::domains::daemon::neovim(ctx, &file_path),
            DaemonCommand::Watchdog => crate::domains::daemon::watchdog(ctx),
        },
        Command::Self_(c) => match c {
            SelfCommand::Map => crate::domains::self_transform::map(ctx),
            SelfCommand::Evolve => crate::domains::self_transform::evolve(ctx),
            SelfCommand::Apply {
                proposal_id,
                dry_run,
                checkpoint,
            } => crate::domains::self_transform::apply(ctx, proposal_id, dry_run, checkpoint),
            SelfCommand::History => crate::domains::self_transform::history(ctx),
            SelfCommand::Learn {
                proposal_id,
                outcome,
            } => crate::domains::self_transform::learn(ctx, proposal_id, &outcome),
            SelfCommand::Accuracy => crate::domains::self_transform::accuracy(ctx),
            SelfCommand::Calibrate => crate::domains::self_transform::calibrate(ctx),
            SelfCommand::Challenge { intent_id } => {
                crate::domains::self_transform::challenge(ctx, &intent_id)
            }
        },
        Command::Journal(c) => match c {
            JournalCommand::Today => crate::domains::journal::today(ctx),
            JournalCommand::Yesterday => crate::domains::journal::yesterday(ctx),
            JournalCommand::Week => crate::domains::journal::week(ctx),
            JournalCommand::Search { term } => crate::domains::journal::search(ctx, &term),
            JournalCommand::Show { date } => crate::domains::journal::show(ctx, &date),
            JournalCommand::SessionStart => crate::domains::journal::session_start(ctx),
            JournalCommand::DailySummary => crate::domains::journal::daily_summary(ctx),
        },
        Command::Docs(c) => match c {
            DocsCommand::Commands => crate::domains::docs::commands(ctx),
            DocsCommand::List => crate::domains::docs::list(ctx),
        },
        Command::Values(c) => match c {
            ValuesCommand::List => crate::domains::alignment::values_list(ctx),
            ValuesCommand::Define {
                statement,
                weight,
                scope,
            } => crate::domains::alignment::values_define(ctx, &statement, weight, &scope),
            ValuesCommand::Remove { id } => crate::domains::alignment::values_remove(ctx, id),
            ValuesCommand::Weight { id, weight } => {
                crate::domains::alignment::values_weight(ctx, id, weight)
            }
        },
        Command::Align(c) => match c {
            AlignCommand::Check { subject } => {
                crate::domains::alignment::align_check(ctx, &subject)
            }
            AlignCommand::Drift => crate::domains::alignment::align_drift(ctx),
            AlignCommand::Report { weeks_ago } => {
                crate::domains::alignment::align_report(ctx, weeks_ago)
            }
        },
        Command::Engines(c) => match c {
            EnginesCommand::Status => crate::domains::engines::status(ctx),
            EnginesCommand::Sync { engine } => crate::domains::engines::sync(ctx, &engine),
            EnginesCommand::Signals => crate::domains::engines::signals(ctx),
            EnginesCommand::Check => crate::domains::engines::check(ctx),
            EnginesCommand::Process => crate::domains::engines::process(ctx),
            EnginesCommand::UpgradeLog => crate::domains::engines::upgrade_log(ctx),
        },
        Command::Events(c) => match c {
            EventsCommand::Status => crate::domains::events::status(ctx),
            EventsCommand::Archive => crate::domains::events::archive(ctx),
            EventsCommand::EmitV2 {
                type_name,
                payload,
                caused_by,
            } => crate::domains::events::emit_v2(ctx, &type_name, &payload, caused_by),
            EventsCommand::Replay { from_seq, to_seq } => {
                crate::domains::events::replay(ctx, from_seq, to_seq)
            }
            EventsCommand::Chain { seq } => crate::domains::events::chain(ctx, seq),
            EventsCommand::StatusV2 => crate::domains::events::status_v2(ctx),
            EventsCommand::List => crate::domains::events::list(ctx),
            EventsCommand::Since { duration } => crate::domains::events::since(ctx, &duration),
            EventsCommand::Filter { domain } => crate::domains::events::filter(ctx, &domain),
            EventsCommand::Watch => crate::domains::events::watch(ctx),
        },
        Command::Ledger(c) => {
            ctx.capabilities.require(
                "ledger",
                &[
                    Capability::OrchestratorAccess,
                    Capability::FilesystemReadHome,
                ],
            )?;
            match c {
                LedgerCommand::Stats => crate::domains::events::ledger_stats(ctx),
                LedgerCommand::Query { domain } => {
                    crate::domains::events::ledger_query(ctx, &domain)
                }
                LedgerCommand::Export => crate::domains::events::ledger_export(ctx),
                LedgerCommand::Indexes => crate::domains::events::ledger_indexes(ctx),
            }
        }
        Command::Why(c) => match c {
            WhyCommand::Summary => crate::domains::events::why_summary(ctx),
            WhyCommand::Health => crate::domains::events::why_health(ctx),
            WhyCommand::Domain { domain } => crate::domains::events::why_domain(ctx, &domain),
            WhyCommand::Visual => crate::domains::events::why_visual(ctx),
            WhyCommand::Attention => crate::domains::events::why_attention(ctx),
            WhyCommand::HealthSince { since } => {
                crate::domains::events::why_health_since(ctx, &since)
            }
            WhyCommand::Causal { domain } => crate::domains::events::why_causal(ctx, &domain),
            WhyCommand::Chain => crate::domains::events::why_chain(ctx),
            WhyCommand::Correlate { domain_a, domain_b } => {
                crate::domains::events::why_correlate(ctx, &domain_a, &domain_b)
            }
            WhyCommand::Suggest => crate::domains::events::why_suggest(ctx),
            WhyCommand::Workspace => crate::domains::events::why_workspace(ctx),
            WhyCommand::Focus => crate::domains::events::why_focus(ctx),
        },
        Command::Trace(c) => match c {
            TraceCommand::Last => crate::domains::events::trace_last(ctx),
            TraceCommand::Domain { domain } => crate::domains::events::trace_domain(ctx, &domain),
        },
        Command::Checkpoint(c) => match c {
            CheckpointCommand::Create { name, notes } => {
                crate::domains::checkpoint::create(ctx, &name, notes.as_deref())
            }
            CheckpointCommand::List => crate::domains::checkpoint::list(ctx),
            CheckpointCommand::Diff { name } => crate::domains::checkpoint::diff(ctx, &name),
            CheckpointCommand::LastGood => crate::domains::checkpoint::last_good(ctx),
        },
        Command::Simulate(c) => match c {
            SimulateCommand::Doctor => crate::domains::simulate::doctor(ctx),
            SimulateCommand::Scenario { description } => {
                crate::domains::simulate::scenario(ctx, &description)
            }
        },
        Command::Delegate(cmd) => match cmd {
            DelegateCommand::Simulate { action } => {
                crate::domains::delegate::simulate(ctx, &action)
            }
            DelegateCommand::Contracts => crate::domains::delegate::contracts(ctx),
            DelegateCommand::History => crate::domains::delegate::history(ctx),
            DelegateCommand::Accuracy => crate::domains::delegate::accuracy(ctx),
            DelegateCommand::Suspend => crate::domains::delegate::suspend(ctx),
            DelegateCommand::Counterfactuals => crate::domains::delegate::counterfactuals(ctx),
            DelegateCommand::LogCounterfactual {
                proposed,
                human,
                matched,
                confidence,
            } => crate::domains::delegate::log_counterfactual(
                ctx, &proposed, &human, matched, confidence,
            ),
            DelegateCommand::AccuracyReport => crate::domains::delegate::accuracy_report(ctx),
            DelegateCommand::Activate { contract } => {
                crate::domains::delegate::activate(ctx, &contract)
            }
        },

        Command::Knowledge(c) => match c {
            KnowledgeCommand::Search { term } => crate::domains::knowledge::search(ctx, &term),
            KnowledgeCommand::Patterns { domain } => {
                crate::domains::knowledge::patterns(ctx, domain.as_deref())
            }
            KnowledgeCommand::Accuracy => crate::domains::knowledge::accuracy(ctx),
            KnowledgeCommand::Add {
                description,
                domain,
                resolution,
            } => crate::domains::knowledge::add(
                ctx,
                &domain.unwrap_or_else(|| "general".to_string()),
                &description,
                &resolution.unwrap_or_default(),
            ),
            KnowledgeCommand::Seed => crate::domains::knowledge::seed_lessons(ctx),
            KnowledgeCommand::Show { id } => crate::domains::knowledge::show(ctx, &id),
            KnowledgeCommand::Outcome { id, correct } => {
                let is_correct = matches!(
                    correct.to_lowercase().as_str(),
                    "yes" | "true" | "y" | "1" | "correct"
                );
                crate::domains::knowledge::record_outcome(ctx, &id, is_correct)
            }
        },
        Command::FridayArch(c) => match c {
            FridayArchCommand::Run => crate::domains::friday_arch::run(ctx),
            FridayArchCommand::Models => crate::domains::friday_arch::show_models(ctx),
            FridayArchCommand::Proposals => crate::domains::friday_arch::show_proposals(ctx),
            FridayArchCommand::Contradictions => {
                let c = crate::domains::friday_arch::detect_contradictions(ctx)?;
                for (a, b, d) in &c {
                    println!("  {} ↔ {}: {}", a, b, d);
                }
                if c.is_empty() {
                    println!("  No active contradictions");
                }
                Ok(())
            }
            FridayArchCommand::TrustDecay => crate::domains::friday_arch::decay_trust(ctx),
            FridayArchCommand::Usefulness => crate::domains::friday_arch::show_usefulness(ctx),
            FridayArchCommand::Simulate { command } => {
                crate::domains::friday_arch::simulate(ctx, &command)
            }
            FridayArchCommand::SimulateAccuracy => {
                crate::domains::friday_arch::resolve_simulation_accuracy(ctx)
            }
            FridayArchCommand::SimulateStats => {
                crate::domains::friday_arch::show_simulation_accuracy(ctx)
            }
            FridayArchCommand::Propose => crate::domains::friday_arch::generate_proposal(ctx),
            FridayArchCommand::Approve { id } => {
                crate::domains::friday_arch::approve_proposal(ctx, &id)
            }
            FridayArchCommand::Reject { id } => {
                crate::domains::friday_arch::reject_proposal(ctx, &id)
            }
        },
        Command::Synthesize(c) => match c {
            SynthesizeCommand::Now => crate::domains::synthesis::cmd_now(ctx),
            SynthesizeCommand::Brief => crate::domains::synthesis::cmd_brief(ctx),
            SynthesizeCommand::History => crate::domains::synthesis::cmd_history(ctx),
        },
        Command::Friday(c) => match c {
            FridayCommand::Status => crate::domains::friday::status(ctx),
            FridayCommand::Ask { question } => crate::domains::friday::ask(ctx, &question),
            FridayCommand::Observe => crate::domains::friday::run_observe(ctx),
            FridayCommand::ExtractPatterns => crate::domains::friday::extract_patterns(ctx),
            FridayCommand::Suggest => crate::domains::friday::suggest(ctx),
            FridayCommand::UpdatePersonality => crate::domains::friday::update_personality(ctx),
            FridayCommand::SeedKnowledge => crate::domains::friday::seed_linux_knowledge(ctx),
            FridayCommand::LearningLoop => crate::domains::friday::learning_loop(ctx),
            FridayCommand::NameAbstraction { name, description } => {
                crate::domains::friday::name_abstraction(ctx, &name, &description)
            }
            FridayCommand::Vocabulary => crate::domains::friday::list_vocabulary(ctx),
            FridayCommand::ProposeIntent => crate::domains::friday::propose_intent(ctx),
            FridayCommand::Phase2Init => crate::domains::friday::phase2::init(ctx),
            FridayCommand::Phase2Status => crate::domains::friday::phase2::phase2_status(ctx),
            FridayCommand::Plan => crate::domains::friday::phase2::plan(ctx),
            FridayCommand::TemporalModels => {
                crate::domains::friday::phase2::show_temporal_models(ctx)
            }
            FridayCommand::DetectTemporalPatterns => {
                crate::domains::friday::phase2::detect_temporal_patterns(ctx)
            }
            FridayCommand::ResolveContradictions => {
                crate::domains::friday::phase2::resolve_contradictions(ctx)
            }
            FridayCommand::HealthForecast => crate::domains::friday::phase2::health_forecast(ctx),
            FridayCommand::InterruptLevel => crate::domains::friday::phase2::interrupt_level(ctx),
            FridayCommand::CrossIntentPatterns => {
                crate::domains::friday::phase2::cross_intent_patterns(ctx)
            }
            FridayCommand::Phase2StatusFull => {
                crate::domains::friday::phase2::phase2_status_full(ctx)
            }
            FridayCommand::SessionStart => crate::domains::friday::planning::session_start(ctx),
            FridayCommand::SessionEnd => crate::domains::friday::planning::session_end(ctx),
            FridayCommand::Context => crate::domains::friday::planning::context(ctx),
            FridayCommand::Infer { verbose } => {
                crate::domains::friday::planning::infer(ctx, verbose)
            }
            FridayCommand::Reason { question } => {
                crate::domains::friday::planning::reason(ctx, &question)
            }
            FridayCommand::Anticipate => crate::domains::friday::planning::anticipate(ctx),
            FridayCommand::Review => crate::domains::friday::planning::review(ctx),
            // INT-244 v22
            FridayCommand::Why { topic } => crate::domains::friday::decisions::why(ctx, &topic),
            FridayCommand::Decide { what, why, ties_to } => {
                crate::domains::friday::decisions::decide(ctx, &what, &why, &ties_to)
            }
            FridayCommand::Decisions => crate::domains::friday::decisions::list_decisions(ctx),
            FridayCommand::MapShow => crate::domains::friday::map::show(ctx),
            FridayCommand::MapUpdate => crate::domains::friday::map::update(ctx),
            FridayCommand::EventBus {
                domain,
                limit,
                json,
            } => crate::domains::friday::events::show_recent(ctx, limit, domain.as_deref(), json),
            FridayCommand::ReasonEngine => crate::domains::friday::reasoning::show(ctx),
            FridayCommand::MapImpact(change) => crate::domains::friday::map::impact(ctx, &change),
            FridayCommand::SelfReview => crate::domains::friday::self_review::run(ctx),
            FridayCommand::Docs => crate::domains::friday::doc_steward::show_proposals(ctx),
            FridayCommand::DocsAnalyze => crate::domains::friday::doc_steward::analyze_commit(ctx),
            FridayCommand::DocsApprove { id } => {
                crate::domains::friday::doc_steward::resolve_proposal(ctx, id, true)
            }
            FridayCommand::DocsDismiss { id } => {
                crate::domains::friday::doc_steward::resolve_proposal(ctx, id, false)
            }
            FridayCommand::Attention | FridayCommand::AttentionDebug => {
                let db_path = zero_core::paths::state_db();
                if let Ok(db) = zero_core::state_db::open_at(
                    std::path::Path::new(&db_path),
                    rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
                ) {
                    crate::domains::friday::attention::show_debug(&db);
                }
                Ok(())
            }
        },
        Command::Deploy(c) => match c {
            DeployCommand::Check { tool } => crate::domains::deploy::check(ctx, &tool),
            DeployCommand::Record {
                tool,
                version,
                outcome,
                duration_ms,
                intent: _,
            } => {
                crate::domains::deploy::record(ctx, &tool, &version, &outcome, duration_ms)?;
                // INT-218: on failure, Friday checks the knowledge engine (INT-368: from here).
                if outcome != "success" {
                    optional_friday(|| {
                        let msg = format!("build failed {}", tool);
                        let _ = crate::domains::friday_arch::speak_on_error(ctx, &msg);
                    });
                }
                Ok(())
            }
            DeployCommand::Log => crate::domains::deploy::log(ctx),
            DeployCommand::Rollback { tool, dry_run } => {
                crate::domains::deploy::rollback(ctx, tool.as_deref(), dry_run)
            }
            DeployCommand::CheckDeps { tool } => crate::domains::deploy::check_deps(&tool),
        },
        Command::Decision(cmd) => match cmd {
            DecisionCommand::Record {
                description,
                intent,
            } => crate::domains::decisions::decide(ctx, &description, intent.as_deref()),
            DecisionCommand::Outcome { id, result, notes } => {
                crate::domains::decisions::outcome(ctx, &id, &result, notes.as_deref())
            }
            DecisionCommand::List { open } => crate::domains::decisions::list(ctx, open),
            DecisionCommand::Hindsight => crate::domains::decisions::hindsight(ctx),
            DecisionCommand::Show { id } => crate::domains::decisions::show(ctx, &id),
            DecisionCommand::Stats => crate::domains::decisions::stats(ctx),
            DecisionCommand::Advise { decision } => {
                crate::domains::decisions::advise(ctx, decision.as_deref())
            }
            DecisionCommand::Heuristics { domain } => {
                crate::domains::decisions::heuristics(ctx, domain.as_deref())
            }
            DecisionCommand::Lessons => crate::domains::decisions::lessons(ctx),
            DecisionCommand::Story => crate::domains::decisions::story(ctx),
            DecisionCommand::Patterns => crate::domains::decisions::patterns(ctx),
            DecisionCommand::Friction => crate::domains::decisions::friction(ctx),
            DecisionCommand::Reversal => crate::domains::decisions::reversal(ctx),
        },

        Command::Deps(cmd) => match cmd {
            DepsCommand::Graph => crate::domains::deps::graph(ctx),
            DepsCommand::Risk => crate::domains::deps::risk(ctx),
            DepsCommand::Audit => crate::domains::deps::audit(ctx),
            DepsCommand::Plan { tool } => crate::domains::deps::plan(ctx, &tool),
            DepsCommand::Blocked => crate::domains::deps::blocked(ctx),
        },
        Command::Snapshot { json, save } => crate::domains::snapshot::narrative(ctx, json, save),
        Command::Narrative { since, intent } => {
            crate::domains::narrative::run(ctx, since.as_deref(), intent.as_deref())
        }
        Command::Bootstrap(cmd) => match cmd {
            BootstrapCommand::Plan => crate::domains::bootstrap::plan(ctx),
            BootstrapCommand::Verify => crate::domains::bootstrap::verify(ctx),
            BootstrapCommand::Diff => crate::domains::bootstrap::diff(ctx),
        },
        Command::Anomaly(cmd) => match cmd {
            AnomalyCommand::Scan => crate::domains::anomaly::scan(ctx),
            AnomalyCommand::History => crate::domains::anomaly::history(ctx),
            AnomalyCommand::Alert => crate::domains::anomaly::alert(ctx),
        },
        Command::Audit(cmd) => match cmd {
            AuditCommand::Scan => crate::domains::audit::scan(ctx),
            AuditCommand::Show { tool } => crate::domains::audit::show(ctx, &tool),
            AuditCommand::Stale => crate::domains::audit::stale(ctx),
            AuditCommand::Coverage => crate::domains::audit::coverage(ctx),
            AuditCommand::Deferral { flag_old } => {
                crate::domains::audit::deferral_list(ctx, flag_old)
            }
        },
        Command::Goals(c) => match c {
            GoalsCommand::List => crate::domains::goals::list(ctx),
            GoalsCommand::Generate => crate::domains::goals::generate(ctx),
            GoalsCommand::Priority => crate::domains::goals::priority(ctx),
            GoalsCommand::Accept { id } => crate::domains::goals::accept(ctx, &id),
            GoalsCommand::Reject { id } => crate::domains::goals::reject(ctx, &id),
            GoalsCommand::Show { id } => crate::domains::goals::show(ctx, &id),
        },
        Command::Stress(c) => match c {
            StressCommand::Events => crate::domains::stress::events(ctx),
            StressCommand::Predict => crate::domains::stress::predict(ctx),
            StressCommand::React => crate::domains::stress::react(ctx),
            StressCommand::Health => crate::domains::stress::health(ctx),
            StressCommand::Intents => crate::domains::stress::intents(ctx),
            StressCommand::Report => crate::domains::stress::report(ctx),
            StressCommand::HealthReport => crate::domains::stress::health_report(ctx),
            StressCommand::Scenario1 => crate::domains::stress::scenario1(ctx),
            StressCommand::Scenario2 => crate::domains::stress::scenario2(ctx),
            StressCommand::Scenario3 => crate::domains::stress::scenario3(ctx),
            StressCommand::Scenario4 => crate::domains::stress::scenario4(ctx),
        },
        Command::Predict(c) => match c {
            PredictCommand::Sessions => crate::domains::predict::sessions(ctx),
            PredictCommand::Cadence => crate::domains::predict::cadence(ctx),
            PredictCommand::Health => crate::domains::predict::health(ctx),
            PredictCommand::Decline => crate::domains::predict::decline(ctx),
            PredictCommand::Intents => crate::domains::predict::intents(ctx),
            PredictCommand::Next => crate::domains::predict::next(ctx),
            PredictCommand::Why { id } => crate::domains::predict::predict_why(ctx, &id),
            PredictCommand::Coupling => crate::domains::predict::coupling(ctx),
            PredictCommand::Churn => crate::domains::predict::churn(ctx),
            PredictCommand::Accuracy => crate::domains::predict::accuracy(ctx),
            PredictCommand::Verify { id, correct } => {
                crate::domains::predict::verify(ctx, &id, correct)
            }
            PredictCommand::CrossSession => crate::domains::predict::cross_session(ctx),
            PredictCommand::MemoryDecay { apply } => {
                crate::domains::predict::memory_decay(ctx, apply)
            }
        },
        Command::React(c) => match c {
            ReactCommand::List => crate::domains::reaction::list(ctx),
            ReactCommand::Rules => crate::domains::reaction::rules_list(ctx),
            ReactCommand::Run => crate::domains::reaction::run(ctx),
            ReactCommand::History => crate::domains::reaction::history(ctx),
            ReactCommand::Explain { id } => crate::domains::reaction::explain(ctx, &id),
            ReactCommand::Discipline => crate::domains::reaction::discipline(ctx),
            ReactCommand::Enable { id } => crate::domains::reaction::enable(ctx, &id),
            ReactCommand::Disable { id } => crate::domains::reaction::disable(ctx, &id),
            ReactCommand::Add {
                id,
                description,
                priority,
                cooldown_m,
            } => crate::domains::reaction::add(ctx, &id, &description, priority, cooldown_m),
            ReactCommand::Bounds => crate::domains::reaction::bounds(ctx),
            ReactCommand::Audit => crate::domains::reaction::audit(ctx),
            ReactCommand::Story => crate::domains::reaction::story(ctx),
            ReactCommand::Coalesce => crate::domains::reaction::coalesce(ctx),
            ReactCommand::DisciplineShow => crate::domains::reaction::discipline_show(ctx),
        },
        Command::Db(c) => match c {
            DbCommand::Backup => crate::domains::db::backup(ctx),
            DbCommand::Restore { file } => crate::domains::db::restore(ctx, &file),
            DbCommand::Verify => crate::domains::db::verify(ctx),
            DbCommand::Status => crate::domains::db::status(ctx),
            DbCommand::Compact => crate::domains::db::compact(ctx),
            DbCommand::Browse { table } => {
                let mut cmd = std::process::Command::new("db-browse");
                if let Some(t) = table {
                    cmd.arg(t);
                }
                let _ = cmd.status();
                Ok(())
            }
        },
        Command::Genealogy(c) => match c {
            GenealogyCommand::Show { id } => crate::domains::genealogy::show(ctx, &id),
            GenealogyCommand::Tree => crate::domains::genealogy::tree(ctx),
            GenealogyCommand::Roots => crate::domains::genealogy::roots(ctx),
            GenealogyCommand::Commit { hash } => crate::domains::genealogy::commit_show(ctx, &hash),
            GenealogyCommand::Commits { id } => {
                crate::domains::genealogy::commits_for_intent(ctx, &id)
            }
            GenealogyCommand::Search { term } => {
                crate::domains::genealogy::commit_search(ctx, &term)
            }
        },
        Command::Integrity(cmd) => match cmd {
            IntegrityCommand::Run => crate::domains::integrity::cmd_run(ctx),
            IntegrityCommand::Status => crate::domains::integrity::cmd_status(ctx),
            IntegrityCommand::Log => crate::domains::integrity::cmd_log(ctx),
            IntegrityCommand::Fix { dry_run } => crate::domains::integrity::cmd_fix(ctx, dry_run),
            IntegrityCommand::Apply { id } => crate::domains::integrity::cmd_apply(ctx, &id),
            IntegrityCommand::Heal { dry_run } => crate::domains::integrity::cmd_heal(ctx, dry_run),
            IntegrityCommand::Trend => crate::domains::integrity::cmd_trend(ctx),
        },
        Command::Autonomy(cmd) => match cmd {
            AutonomyCommand::MandateList => crate::domains::autonomy::mandate_list(ctx),
            AutonomyCommand::MandateSet { rule } => {
                crate::domains::autonomy::mandate_set(ctx, &rule)
            }
            AutonomyCommand::MandateRevoke { id } => {
                crate::domains::autonomy::mandate_revoke(ctx, &id)
            }
            AutonomyCommand::MandateRevokeAll => crate::domains::autonomy::mandate_revoke_all(ctx),
            AutonomyCommand::Pending => crate::domains::autonomy::autonomy_pending(ctx),
            AutonomyCommand::Run => crate::domains::autonomy::autonomy_run(ctx),
            AutonomyCommand::Log => crate::domains::autonomy::autonomy_log(ctx),
            AutonomyCommand::Revert => crate::domains::autonomy::autonomy_revert(ctx),
            AutonomyCommand::TrustScore => crate::domains::autonomy::trust_score(ctx),
            AutonomyCommand::TrustHistory => crate::domains::autonomy::trust_history(ctx),
            AutonomyCommand::TrustExpand => crate::domains::autonomy::trust_expand(ctx),
        },
        Command::Partner(cmd) => crate::domains::partner::dispatch(cmd, ctx),
        Command::Registry(cmd) => match cmd {
            RegistryCommand::List => crate::domains::registry::list(ctx),
            RegistryCommand::Show { name } => crate::domains::registry::show(ctx, &name),
            RegistryCommand::Retire { name } => crate::domains::registry::retire(ctx, &name),
            RegistryCommand::Unretire { name } => crate::domains::registry::unretire(ctx, &name),
            RegistryCommand::RealityCheck => crate::domains::registry::reality_check(ctx),
        },
        Command::Strategy(c) => match c {
            StrategyCommand::Now => crate::domains::strategy::now(ctx),
            StrategyCommand::Week => crate::domains::strategy::week(ctx),
            StrategyCommand::Quarter => crate::domains::strategy::quarter(ctx),
            StrategyCommand::Sequence { goal_id } => {
                crate::domains::strategy::sequence(ctx, &goal_id)
            }
            StrategyCommand::Unblock => crate::domains::strategy::unblock(ctx),
            StrategyCommand::Tradeoff { action } => {
                crate::domains::strategy::tradeoff(ctx, &action)
            }
            StrategyCommand::Conflicts => crate::domains::strategy::conflicts(ctx),
            StrategyCommand::Coherence => crate::domains::strategy::coherence(ctx),
            StrategyCommand::Merge { goal1, goal2 } => {
                crate::domains::strategy::merge(ctx, &goal1, &goal2)
            }
            StrategyCommand::FridayReadiness => crate::domains::strategy::friday_readiness(ctx),
            StrategyCommand::Trust => crate::domains::strategy::trust(ctx),
            StrategyCommand::Gap => crate::domains::strategy::gap(ctx),
            StrategyCommand::History => crate::domains::strategy::history(ctx),
            StrategyCommand::Learn {
                strategy_id,
                outcome,
            } => crate::domains::strategy::learn(ctx, &strategy_id, &outcome),
            StrategyCommand::Review => crate::domains::strategy::review(ctx),
            StrategyCommand::Next { list, why } => {
                crate::domains::strategy::next(ctx, list, why.as_deref())
            }
            StrategyCommand::Queue => crate::domains::strategy::queue(ctx),
            StrategyCommand::Blockers => crate::domains::strategy::blockers(ctx),
        },
        Command::Plan(c) => match c {
            PlanCommand::Generate { goal_id } => crate::domains::planning::generate(ctx, &goal_id),
            PlanCommand::Review { id } => crate::domains::planning::review(ctx, &id),
            PlanCommand::Simulate { id } => crate::domains::planning::simulate_plan(ctx, &id),
            PlanCommand::List => crate::domains::planning::list(ctx),
        },
        Command::Tradeoff(c) => match c {
            TradeoffCommand::Analyze { decision } => {
                crate::domains::tradeoffs::analyze(ctx, &decision)
            }
            TradeoffCommand::History => crate::domains::tradeoffs::history(ctx),
            TradeoffCommand::Balance => crate::domains::tradeoffs::balance(ctx),
        },
        Command::Prioritize(c) => match c {
            PrioritizeCommand::Run => crate::domains::prioritize::prioritize(ctx),
            PrioritizeCommand::Explain => crate::domains::prioritize::explain(ctx),
        },
        Command::Autobiography(c) => match c {
            AutobiographyCommand::Narrate { version } => {
                crate::domains::autobiography::narrate(ctx, version.as_deref())
            }
        },
        Command::Evolution(c) => match c {
            EvolutionCommand::Map => crate::domains::evolution::map(ctx),
            EvolutionCommand::Tools => crate::domains::evolution::tools(ctx),
            EvolutionCommand::Suggest => crate::domains::evolution::suggest(ctx),
            EvolutionCommand::EvolvePropose => crate::domains::evolution::evolve_propose(ctx),
            EvolutionCommand::EvolveList => crate::domains::evolution::evolve_list(ctx),
            EvolutionCommand::EvolveAccept { id } => {
                crate::domains::evolution::evolve_accept(ctx, &id)
            }
            EvolutionCommand::EvolveReject { id } => {
                crate::domains::evolution::evolve_reject(ctx, &id)
            }
            EvolutionCommand::FutureSim { change } => {
                crate::domains::evolution::future_sim(ctx, &change)
            }
            EvolutionCommand::FutureRisk { change } => {
                crate::domains::evolution::future_risk(ctx, &change)
            }
            EvolutionCommand::FutureImpact { change } => {
                crate::domains::evolution::future_impact(ctx, &change)
            }
        },
        Command::Capabilities { json, domain } => {
            crate::domains::capabilities::list(ctx, json, domain.as_deref())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::optional_friday;

    #[test]
    fn a_panicking_optional_step_does_not_propagate() {
        optional_friday(|| panic!("optional step failed on purpose"));
    }

    #[test]
    fn an_optional_step_that_succeeds_runs() {
        let mut ran = false;
        optional_friday(|| ran = true);
        assert!(ran);
    }
}
