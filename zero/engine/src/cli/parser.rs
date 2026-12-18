use clap::{Args, Parser, Subcommand};

#[derive(Parser)]
#[command(name = "core")]
#[command(version = env!("CARGO_PKG_VERSION"), long_version = env!("CARGO_PKG_VERSION"))]
#[command(about = "0-Core \u{2014} single orchestrator binary")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand)]
pub enum Commands {
    /// INT-251 v23 Pillar 5 -- The One-Mind Answer
    #[command(name = "status", about = "State in one coherent narrative")]
    Status,
    /// Deploy intelligence -- check, record, log
    Deploy {
        #[command(subcommand)]
        command: DeployCommands,
    },
    /// Friday -- The Living Intelligence
    Friday {
        #[command(subcommand)]
        command: FridayCommands,
    },
    /// Core v18 Synthesis Engine
    Synthesize {
        #[command(subcommand)]
        command: SynthesizeCommands,
    },
    /// Friday Knowledge Engine -- situated lessons
    Knowledge {
        #[command(subcommand)]
        command: KnowledgeCommands,
    },
    /// Friday Formal Architecture -- Meta-Interpretation Engine
    FridayArch {
        #[command(subcommand)]
        command: FridayArchCommands,
    },
    Version,
    /// INT-269 -- is this the machine and tree Project 0 thinks it is?
    Fingerprint {
        #[command(subcommand)]
        command: FingerprintCommands,
    },
    Doctor {
        #[command(subcommand)]
        command: DoctorCommands,
    },
    /// Manage ecosystem plugins
    Plugin {
        #[command(subcommand)]
        command: PluginCommands,
    },
    Zone {
        #[arg(long)]
        icon: bool,
        #[arg(long)]
        label: bool,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        health: bool,
    },
    Intent {
        #[command(subcommand)]
        command: IntentCommands,
    },
    Bug {
        #[command(subcommand)]
        command: Option<BugCommands>,
    },
    /// INT-307: the findings screen. Same framework as cheat.
    Findings,
    Profile {
        #[command(subcommand)]
        command: ProfileCommands,
    },
    Security {
        #[command(subcommand)]
        command: SecurityCommands,
    },
    Sandbox {
        #[command(subcommand)]
        command: SandboxCommands,
    },
    Fetch {
        #[arg(long)]
        health_check: bool,
    },
    Git {
        #[command(subcommand)]
        command: GitCommands,
    },
    Workspace {
        #[command(subcommand)]
        command: WorkspaceCommands,
    },
    Release {
        #[command(subcommand)]
        command: ReleaseCommands,
    },
    Notify {
        #[command(subcommand)]
        command: NotifyCommands,
    },
    Lock {
        #[arg(long)]
        health_check: bool,
    },
    /// Core v17 — Pattern Weight Engine
    Weight {
        #[command(subcommand)]
        command: WeightCommands,
    },
    /// Query zero-daemon v2 — background brain
    Daemon {
        #[command(subcommand)]
        command: DaemonCommands,
    },
    /// Core v16 — Self-Transformation: Project 0 Redesigns Itself
    Self_ {
        #[command(subcommand)]
        command: SelfCommands,
    },
    /// Journal — the system writes its own story
    Journal {
        #[command(subcommand)]
        command: JournalCommands,
    },
    /// Documentation — access guides and references
    Docs {
        #[command(subcommand)]
        command: DocsCommands,
    },
    /// Declared values system — define and manage your principles
    Values {
        #[command(subcommand)]
        command: ValuesCommands,
    },
    /// Alignment checking — verify behavior matches declared values
    Align {
        #[command(subcommand)]
        command: AlignCommands,
    },
    /// Engine coordination layer — synchronize and monitor all engines
    Engines {
        #[command(subcommand)]
        command: EnginesCommands,
    },
    /// Query the event ledger
    Events {
        #[command(subcommand)]
        command: EventsCommands,
    },
    /// Ledger analytics — query and export the event ledger
    Ledger {
        #[command(subcommand)]
        command: LedgerCommands,
    },
    /// Causality engine — why is the system in this state?
    Why {
        #[command(subcommand)]
        command: WhyCommands,
    },
    /// Trace event history with full detail
    Trace {
        #[command(subcommand)]
        command: TraceCommands,
    },
    /// Goal engine — Project 0 chooses where to grow (Core v9)
    Goals {
        #[command(subcommand)]
        command: GoalsCommands,
    },
    /// Stress test engine — verify v11 before v12 builds on top (INT-152)
    Stress {
        #[command(subcommand)]
        command: StressCommands,
    },
    /// Prediction engine — Project 0 anticipates (Core v11)
    Predict {
        #[command(subcommand)]
        command: PredictCommands,
    },
    /// Reaction engine — Project 0 responds without being asked (Core v10)
    React {
        #[command(subcommand)]
        command: ReactCommands,
    },
    /// Strategy engine — Project 0 plans across horizons (Core v12)
    Strategy {
        #[command(subcommand)]
        command: StrategyCommands,
    },
    /// Database backup and recovery (INT-166)
    Db {
        #[command(subcommand)]
        command: DbCommands,
    },
    /// Genealogy — Project 0 remembers how it grew (INT-153)
    Genealogy {
        #[command(subcommand)]
        command: GenealogyCommands,
    },
    /// Integrity — consistency oracle and self-repair engine (INT-184)
    Integrity {
        #[command(subcommand)]
        command: IntegrityCommands,
    },
    /// Autonomy — mandate system and autonomous action engine (INT-156)
    Autonomy {
        #[command(subcommand)]
        command: AutonomyCommands,
    },
    /// Partner — collaborative intent creation and shared decision making (v14)
    Partner {
        #[command(subcommand)]
        command: PartnerCommands,
    },
    /// Registry — manage the tool registry (INT-183)
    Registry {
        #[command(subcommand)]
        command: RegistryCommands,
    },
    /// Task planning — break accepted goals into concrete steps (Core v9)
    Plan {
        #[command(subcommand)]
        command: PlanCommands,
    },
    /// Tradeoff engine — surface competing values in decisions (Core v9)
    Tradeoff {
        #[command(subcommand)]
        command: TradeoffCommands,
    },
    /// Dynamic prioritization — rerank goals by live conditions (Core v9)
    Prioritize {
        #[command(subcommand)]
        command: PrioritizeCommands,
    },
    /// Intent autobiography — Project 0 narrates its own goal history (Core v9)
    Autobiography {
        #[command(subcommand)]
        command: AutobiographyCommands,
    },
    Evolution {
        #[command(subcommand)]
        command: EvolutionCommands,
    },
    Simulate {
        #[command(subcommand)]
        command: SimulateCommands,
    },
    /// Delegation engine — trust contracts and safe autonomy simulation
    Delegate {
        #[command(subcommand)]
        command: DelegateCommands,
    },
    /// Checkpoint system state for recovery
    Checkpoint {
        #[command(subcommand)]
        command: CheckpointCommands,
    },
    /// Show capability requirements for all domains
    /// Record and track decisions with context snapshots
    Decision {
        #[command(subcommand)]
        command: DecisionCommands,
    },
    /// Auto-derived heuristics from decision corpus
    Heuristics {
        /// Filter by domain
        #[arg(short, long)]
        domain: Option<String>,
    },
    /// Dependency intelligence
    Deps {
        #[command(subcommand)]
        command: DepsCommands,
    },
    /// Narrative — the story of how Project 0 became what it is
    Narrative {
        /// Show narrative since a version (e.g. v10.0.0)
        #[arg(long)]
        since: Option<String>,
        /// Show narrative for a specific intent ID
        #[arg(long)]
        intent: Option<String>,
    },
    /// Snapshot narrative — Project 0 writes its own autobiography
    Snapshot {
        /// Output as machine-readable JSON reconstruction seed
        #[arg(long)]
        json: bool,
        /// Save both markdown and JSON to runtime/snapshots/
        #[arg(long)]
        save: bool,
    },
    /// Bootstrap intelligence — rebuild guidance
    Bootstrap {
        #[command(subcommand)]
        command: BootstrapCommands,
    },
    /// Detect unexpected system changes
    Anomaly {
        #[command(subcommand)]
        command: AnomalyCommands,
    },
    /// Audit tool health and intelligence
    Audit {
        #[command(subcommand)]
        command: AuditCommands,
    },
    /// What Project 0 has learned — heuristics summary
    Lessons,
    /// The narrative — 30 day story
    Story,
    /// Judgment advisory for current system state
    Advise {
        /// Optional planned decision to evaluate
        decision: Option<String>,
    },
    /// Record a decision directly (shorthand for decision record)
    Decide {
        /// Description of the decision
        description: String,
        /// Related intent ID (e.g. INT-109)
        #[arg(short, long)]
        intent: Option<String>,
    },
    /// View decision hindsight summary
    Hindsight,
    Capabilities {
        /// Output as JSON
        #[arg(long)]
        json: bool,
        /// Show only a specific domain
        #[arg(long)]
        domain: Option<String>,
    },
}

#[derive(Subcommand, Clone)]
pub enum DeployCommands {
    /// Pre-deploy health gate + dependency check
    Check { tool: String },
    /// Record deploy outcome to state.db
    Record {
        tool: String,
        version: String,
        outcome: String,
        #[arg(long, default_value = "0")]
        duration_ms: i64,
        #[arg(long)]
        intent: Option<String>,
    },
    /// Show recent deploy history
    Log,
    /// Rollback tool to previous version
    Rollback {
        tool: Option<String>,
        #[arg(long)]
        dry_run: bool,
    },
    /// Show full dependency graph for a tool
    #[command(name = "check-deps")]
    CheckDeps { tool: String },
}
#[derive(Subcommand, Clone)]
pub enum KnowledgeCommands {
    /// Search knowledge base
    Search { term: String },
    /// Show patterns by domain
    Patterns { domain: Option<String> },
    /// Show accuracy by domain
    Accuracy,
    /// Add a lesson manually -- `core knowledge add "fact" [domain] [resolution]`
    Add {
        /// The fact/description to record
        description: String,
        /// Domain (default: general)
        domain: Option<String>,
        /// Resolution or context (default: empty)
        resolution: Option<String>,
    },
    /// Seed lessons
    Seed,
    /// Show full entry detail
    Show { id: String },
    /// Record outcome: `core knowledge outcome <id> yes|no`
    Outcome { id: String, correct: String },
}

#[derive(Subcommand, Clone)]
pub enum FridayArchCommands {
    /// Run full meta-interpretation cycle
    Run,
    /// Show Friday models and trust scores
    Models,
    /// Show pending proposals
    Proposals,
    /// Show active contradictions
    Contradictions,
    /// Run trust decay on all Friday models
    TrustDecay,
    /// Show Friday usefulness metrics
    Usefulness,
    /// Simulate a command -- predict outcome before execution
    Simulate { command: String },
    /// Resolve simulation predictions against actual outcomes
    SimulateAccuracy,
    /// Show simulation accuracy stats
    SimulateStats,
    /// Generate a new Friday proposal from current context
    Propose,
    /// Approve a pending Friday proposal
    Approve { id: String },
    /// Reject a pending Friday proposal
    Reject { id: String },
}

#[derive(Subcommand, Clone)]
pub enum SynthesizeCommands {
    /// Generate synthesis snapshot now
    Now,
    /// Show current Friday brief
    Brief,
    /// Show synthesis history
    History,
}

#[derive(Subcommand, Clone)]
pub enum FridayCommands {
    /// Show what Friday has observed and learned
    Status,
    /// Ask Friday a question about Project 0
    Ask { question: String },
    /// Trigger observation cycle manually
    Observe,
    /// Extract patterns from shell history
    ExtractPatterns,
    /// Get Friday's evidence-based suggestion
    Suggest,
    /// Update personality from interaction data
    UpdatePersonality,
    /// Seed Linux/Rust/Project 0 knowledge base
    SeedKnowledge,
    /// Run the learning loop
    LearningLoop,
    /// Name a friday abstraction
    NameAbstraction { name: String, description: String },
    /// List Friday vocabulary
    Vocabulary,
    /// Friday proposes a new intent
    ProposeIntent,
    /// Initialize Friday Phase 2 -- temporal models and persistent state
    Phase2Init,
    /// Show Friday Phase 2 status
    Phase2Status,
    /// Friday proposes a multi-step strategic plan
    Plan,
    /// Show Friday temporal models
    TemporalModels,
    /// Detect cross-session temporal patterns and validate models
    DetectTemporalPatterns,
    /// Propose resolutions for active contradictions
    ResolveContradictions,
    /// Predict health trajectory 24-72h ahead
    HealthForecast,
    /// Show trust-modulated interrupt levels for all models
    InterruptLevel,
    /// Detect patterns spanning multiple intents
    CrossIntentPatterns,
    /// Show full Phase 2 status
    Phase2StatusFull,
    /// INT-234 -- session lifecycle: start session (fsh launch hook)
    SessionStart,
    /// INT-234 -- session lifecycle: end session (fsh exit hook)
    SessionEnd,
    /// INT-234 -- show current session buffer (last 10 exchanges)
    Context,
    /// INT-234 Gate 6 -- run forward-chaining inference across templates
    Infer {
        /// Show all template evaluations, not just fired conclusions
        #[arg(long)]
        verbose: bool,
    },
    /// INT-234 Gate 7 -- chain facts to answer a question
    Reason {
        /// The question to reason about
        question: String,
    },
    /// INT-234 Gate 8 -- predict next action using session + temporal models
    Anticipate,
    /// INT-234 Gate 9 -- session-aware briefing combining inference + anticipation
    Review,
    /// INT-244 v22 -- query the decision record ("why did we do X?")
    Why {
        /// Topic to look up in the decision record
        topic: String,
    },
    /// INT-244 v22 -- record an architectural decision
    Decide {
        /// What was decided
        what: String,
        /// Why this path was chosen
        why: String,
        /// Intent or commit this ties to (optional)
        ties_to: String,
    },
    /// INT-244 v22 -- list all recorded decisions
    Decisions,
    /// Tool, crate, and intent map from the tree and from git
    Map {
        #[command(subcommand)]
        action: Option<FridayMapCommand>,
    },
    /// INT-244 v22 -- update the system map from current state
    MapUpdate,
    #[command(
        name = "reason-engine",
        about = "INT-251 v23 -- run reasoning engine on event stream"
    )]
    ReasonEngine,
    #[command(
        name = "event-bus",
        about = "INT-251 v23 -- show recent event bus activity"
    )]
    EventBus {
        #[arg(
            short = 'd',
            long,
            help = "Filter by domain (e.g. doctor, git, shell, compositor)"
        )]
        domain: Option<String>,
        #[arg(
            short = 'l',
            long,
            default_value = "50",
            help = "Number of events to show"
        )]
        limit: usize,
        #[arg(long, help = "Output as JSON")]
        json: bool,
    },
    /// INT-244 v22 -- show Friday self-review for last session
    SelfReview,
    /// INT-244 v22 Pillar 1 -- show pending doc proposals
    Docs,
    /// INT-244 v22 Pillar 1 -- analyze last commit for doc proposals
    DocsAnalyze,
    /// INT-244 v22 Pillar 1 -- approve a doc proposal
    DocsApprove {
        /// Proposal ID to approve
        id: i64,
    },
    /// INT-244 v22 Pillar 1 -- dismiss a doc proposal
    DocsDismiss {
        /// Proposal ID to dismiss
        id: i64,
    },
    /// Show Friday attention debug (INT-277)
    Attention,
    /// Show attention stats (INT-277)
    AttentionDebug,
}

/// `core friday map` with no subcommand shows the tree. `impact` names one file.
#[derive(Subcommand, Clone)]
pub enum FridayMapCommand {
    /// Intents, tools, and crates that touched one file
    Impact {
        /// Path relative to the repository
        file: String,
    },
}

#[derive(Subcommand)]
pub enum DoctorCommands {
    /// Run full health check
    Run,
    /// Audit aliases
    Aliases { subcmd: Option<String> },
    /// Check configuration entropy/drift
    Entropy {
        #[arg(long)]
        baseline: bool,
        #[arg(long)]
        trends: bool,
        #[arg(long)]
        json: bool,
    },
    /// Check binary manifest drift
    Bins { subcmd: Option<String> },
    /// Health trend analysis — pattern over time
    Trend,
    /// Health forecast — predicted trajectory
    Forecast,
    /// Generate deterministic rebuild plan
    Rebuild,
    /// Quick health check — critical checks only
    Quick,
    /// Show health score history over time
    History,
    /// Run ONE check by id, read-only -- no history row, cache or event (INT-269)
    Check {
        /// The check id, as declared in registry/doctor/checks.toml
        id: String,
    },
}

/// `core intent seals` (INT-274) and `core intent seals check` (INT-306).
#[derive(Args)]
pub struct SealsArgs {
    #[command(subcommand)]
    pub command: Option<SealsCommand>,
    /// How many commits back from HEAD. Exit 0 nothing broken or unproven, 1 a seal is broken,
    /// 2 a seal names a plan that is not kept, 3 could not answer.
    #[arg(short = 'n', default_value = "15")]
    pub n: String,
    /// Only commits whose Intent: trailer names this intent (INT-x or x)
    #[arg(long)]
    pub intent: Option<String>,
}

/// `core intent seals check <range>` -- each commit in a git rev-list range that carries Intent:.
#[derive(Subcommand)]
pub enum SealsCommand {
    /// Intact passes. Release: is exempt and the line says so. NoSeal, NoNote and Broken fail.
    Check {
        /// git rev-list arguments: a range, or a sha then --not --remotes
        #[arg(
            required = true,
            num_args = 1..,
            trailing_var_arg = true,
            allow_hyphen_values = true
        )]
        range: Vec<String>,
    },
}

#[derive(Subcommand)]
pub enum IntentCommands {
    /// Inspect local intent evidence without initializing the runtime
    Readiness {
        #[arg(value_parser = clap::value_parser!(u32).range(1..))]
        id: u32,
        #[arg(long)]
        json: bool,
        /// Compare the exact bytes of a local plan with the latest matching commit note
        #[arg(long)]
        plan: Option<std::path::PathBuf>,
        /// Compare evidence with an explicitly supplied readiness JSON report
        #[arg(long)]
        previous: Option<std::path::PathBuf>,
        /// Show full paths, hashes and diagnostic evidence
        #[arg(long, conflicts_with = "json")]
        details: bool,
    },
    /// Set focused intent
    Focus {
        id: String,
    },
    /// Clear focused intent
    Unfocus,
    /// Show current focus and workflow state
    Status,
    /// Detect if work has drifted from focused intent
    Drift,
    /// Transition intent to in-progress and set focus
    Start {
        id: String,
    },
    /// Mark intent as complete and move to complete/. Versions are decided first.
    Complete {
        id: String,
        /// Decide one touched crate: tool=patch, minor, major or skip. Repeatable.
        #[arg(long = "bump", value_name = "TOOL=LEVEL")]
        bump: Vec<String>,
        /// Record every touched crate that no --bump names as skipped.
        #[arg(long)]
        skip_bumps: bool,
    },
    /// Interactive wizard -- prompts for category, title, status, tags.
    /// The four flags file an intent without a terminal.
    Add {
        /// Suggest tags from active intents and recent commits
        #[arg(long)]
        smart: bool,
        /// Shelf: open, decisions, experiments, philosophy, incidents
        #[arg(long)]
        category: Option<String>,
        /// Intent title
        #[arg(long)]
        title: Option<String>,
        /// A known status word
        #[arg(long)]
        status: Option<String>,
        /// Comma-separated tags
        #[arg(long)]
        tags: Option<String>,
    },
    /// Store a plan under refs/notes/seals and print its seal. Does not push.
    Note {
        /// Path to the plan file
        plan: String,
        /// Commit the note attaches to. Defaults to HEAD.
        commit: Option<String>,
    },
    New {
        /// Category: open is the only lifecycle shelf. Record shelves are decisions, experiments, philosophy and incidents
        category: String,
        /// Template: feature, fix, arch, study, future, decision, incident, experiment, philosophy
        template: String,
        /// Intent title
        title: String,
    },
    /// Chronological history of every intent
    Timeline,
    /// Show dependency graph for an intent
    Deps {
        /// Intent ID (optional when using --critical-path)
        id: Option<String>,
        /// Show critical path — longest chain to completion
        #[arg(long)]
        critical_path: bool,
    },
    /// Show completion burndown chart
    Burndown,
    /// Show velocity metrics
    Velocity,
    /// Generate git branch name for intent
    Branch {
        id: String,
    },
    List {
        #[arg(long)]
        planned: bool,
        #[arg(long)]
        active: bool,
        #[arg(long)]
        complete: bool,
        #[arg(long)]
        all: bool,
        #[arg(long)]
        cancelled: bool,
        /// Print schema 1 JSON and nothing else. Warnings stay on stderr.
        #[arg(long)]
        json: bool,
    },
    Show {
        id: String,
        /// Print one intent as JSON and nothing else.
        #[arg(long)]
        json: bool,
    },
    Search {
        term: String,
    },
    Stats,
    Validate,
    /// Predict completion date based on gate velocity
    Predict {
        id: String,
    },
    /// Show rich narrative autobiography of an intent
    Story {
        id: String,
    },
    /// Find related intents by tag overlap
    #[command(name = "auto-link")]
    AutoLink {
        id: String,
    },
    /// Show health scores for active intents
    Health {
        /// Show only stalled intents
        #[arg(long)]
        stale: bool,
    },
    /// Open intent file in $EDITOR
    Edit {
        id: String,
    },
    /// Show the gates of one intent, or sweep every intent for unmet gates or for no gates
    Gates {
        /// Intent number, for one intent
        id: Option<String>,
        /// List the active and complete intents with an open gate or a stray open box
        #[arg(long)]
        unmet: bool,
        /// List the active and complete intents that have no gates
        #[arg(long)]
        none: bool,
    },
    /// Show blocked intents and what is blocking them
    Blocked,
    /// Recommend next intent with explanation
    Next,
    /// Session brief -- active intent, velocity, what to do
    Brief,
    /// ASCII dependency graph of all intents
    Graph,
    /// Defer a gate with reason and approval timestamp
    Defer {
        /// Intent ID
        id: String,
        /// Reason for deferral
        reason: String,
    },
    /// Cancel an intent overtaken by reality (records the reason, closes it into closed.tsv and removes the file)
    Cancel {
        /// Intent ID
        id: String,
        /// Reason for cancellation (mandatory)
        #[arg(long)]
        reason: String,
    },
    /// Return an in-progress intent in open/ to planned (rewrites only the status line, does not commit)
    Park {
        /// Intent ID
        id: String,
        /// Reason for parking (mandatory)
        #[arg(long)]
        reason: String,
    },
    /// Override a gate with reason (bypasses gate check, logs reason)
    Override {
        /// Intent ID  
        id: String,
        /// Reason for override
        reason: String,
    },
    /// Trace an intent, a finding, a commit or a seal: what it found, fixed, touched or produced (INT-266)
    Trace {
        /// INT-x (or x), F-x, a commit hash, or a 16-hex seal
        target: String,
    },
    /// Every commit seal in the last N on HEAD, re-checked (INT-274), or check a range (INT-306)
    Seals(SealsArgs),
    /// File a finding: something found and not fixed (INT-266)
    Find {
        /// What was found, in one line
        what: String,
        /// Where it is, as file:line; recorded as unknown when omitted
        #[arg(long)]
        at: Option<String>,
        /// The intent that found it; defaults to the focused intent
        #[arg(long)]
        by: Option<String>,
        /// How serious it is: unrated, low, medium or high; filed as unrated when omitted
        #[arg(long)]
        severity: Option<String>,
    },
    /// Open the ledger panel. Stops safely when quickshell is not on PATH.
    Panel,
}

#[derive(Subcommand)]
pub enum ProfileCommands {
    List,
    Status,
    Switch { name: String },
    History,
    Health,
}

/// INT-300 -- the bug report: the findings ledger read as a report.
#[derive(Subcommand)]
pub enum BugCommands {
    /// The dashboard: what is open, the oldest, how fast bugs get fixed (also: no arguments)
    Dashboard,
    /// The welcome line for the shell banner: bugs: N open (H high), or unknown
    Welcome,
    /// The findings still unresolved, worst first; --all shows every one
    List {
        /// Only this state: open, solved, closed or unknown
        #[arg(long)]
        state: Option<String>,
        /// Only this severity: unrated, low, medium or high
        #[arg(long)]
        severity: Option<String>,
        /// Show every finding, solved and closed too
        #[arg(long)]
        all: bool,
    },
    /// One finding's whole story: the record, then found to solved to sealed
    Show {
        /// The finding, e.g. F-0049
        id: String,
    },
    /// Check the ledger against git: bad Fixes values, missing records, stale closures, empty fields
    Check,
    /// still needs fixing, fixed, new, and closed without a fix
    Report {
        /// Cut new at this day instead of the last release
        #[arg(long)]
        since: Option<String>,
    },
    /// Rate a finding: show the plan, then write it with `apply SEAL`
    Rate {
        /// The finding, e.g. F-0111
        id: String,
        /// The level: unrated, low, medium or high
        level: String,
        /// Nothing to see the plan, or `apply SEAL` to write it
        apply: Vec<String>,
    },
    /// Promote a bug to a real intent: show the plan, then file it with `apply SEAL`
    Promote {
        /// The finding, e.g. F-0113
        id: String,
        /// Nothing to see the plan, or `apply SEAL` to file it
        apply: Vec<String>,
    },
}

impl Default for BugCommands {
    fn default() -> Self {
        BugCommands::Dashboard
    }
}

#[derive(Subcommand)]
pub enum SecurityCommands {
    Scan,
    /// Show debt score — how long each finding has been present
    Debt,
    /// Show finding count trend over time
    Trend,
    Report {
        #[arg(long)]
        all: bool,
    },
    Show {
        id: String,
    },
    History,
    /// Security judgment advisory
    Advise,
    /// Simulate applying a security patch or CVE fix
    Simulate {
        /// Patch name or CVE ID to simulate
        patch: String,
    },
}

#[derive(Subcommand)]
pub enum SandboxCommands {
    Run {
        args: Vec<String>,
    },
    Diff,
    Status,
    Clear,
    Snapshot {
        #[arg(long)]
        target: String,
        #[arg(long)]
        name: String,
    },
    Restore {
        name: String,
    },
    Snapshots,
}

#[derive(Subcommand)]
pub enum GitCommands {
    Status,
    Risk,
    Log {
        #[arg(short, long, default_value = "10")]
        n: u32,
    },
    Verify,
    Commit {
        #[arg(trailing_var_arg = true)]
        args: Vec<String>,
    },
    Sync {
        #[arg(trailing_var_arg = true)]
        args: Vec<String>,
    },
    Quick {
        #[arg(trailing_var_arg = true)]
        args: Vec<String>,
    },
    Branch {
        #[arg(trailing_var_arg = true)]
        args: Vec<String>,
    },
}

#[derive(Subcommand)]
pub enum WorkspaceCommands {
    Recent {
        #[arg(default_value = "today")]
        range: String,
        #[arg(short, long, default_value = "10")]
        limit: u32,
        #[arg(long)]
        full_paths: bool,
    },
}

#[derive(Subcommand)]
pub enum ReleaseCommands {
    Get { package: Option<String> },
}

#[derive(Subcommand)]
pub enum NotifyCommands {
    Send {
        summary: String,
        body: Option<String>,
        #[arg(long, default_value = "normal")]
        urgency: String,
    },
    Status,
}

#[derive(Debug, Clone, Subcommand)]
pub enum WeightCommands {
    /// Show all patterns ranked by weight
    List,
    /// Show Critical and Strong patterns only
    Top,
    /// Scan events and compute pattern weights
    Compute,
    /// Full weight breakdown for a pattern
    Explain { id: String },
    /// Record outcome for calibration
    Calibrate { id: String, outcome: String },
}
#[derive(Debug, Clone, Subcommand)]
pub enum DaemonCommands {
    /// Current daemon health and context
    Status,
    /// Full context snapshot from daemon
    Context,
    /// Recent engine signals
    Signals {
        /// Number of signals to show
        limit: u32,
    },
    /// Neovim context for a file
    Neovim {
        /// File path being edited
        file_path: String,
    },
    /// Health watchdog status
    Watchdog,
}
#[derive(Debug, Clone, Subcommand)]
pub enum SelfCommands {
    /// Architecture coupling analysis
    Map,
    /// Generate structural proposals with confidence + risk
    Evolve,
    /// Apply a proposal (use --dry-run first)
    Apply {
        /// Proposal ID from core self evolve
        proposal_id: i64,
        /// Show what would happen without executing
        #[arg(long)]
        dry_run: bool,
        /// Create checkpoint before applying
        #[arg(long)]
        checkpoint: bool,
    },
    /// Evolution audit trail
    History,
    /// Record outcome of a proposal
    Learn {
        /// Proposal ID
        proposal_id: i64,
        /// Outcome: success or failure
        outcome: String,
    },
    /// Proposal accuracy over time
    Accuracy,
    /// Adjust proposal thresholds based on history
    Calibrate,
    /// Prove-me-wrong mode — stress test a plan
    Challenge {
        /// Intent ID to challenge (e.g. INT-189)
        intent_id: String,
    },
}
#[derive(Debug, Clone, Subcommand)]
pub enum JournalCommands {
    /// Show today's journal entries
    Today,
    /// Show yesterday's journal entries
    Yesterday,
    /// Show this week's journal entries
    Week,
    /// Search journal by keyword
    Search { term: String },
    /// Show journal for a specific date (YYYY-MM-DD)
    Show { date: String },
    /// Write a session-start entry
    SessionStart,
    /// Write a daily summary entry
    DailySummary,
}
#[derive(Debug, Clone, Subcommand)]
pub enum DocsCommands {
    /// Show the core commands guide
    Commands,
    /// List available documentation
    List,
}
#[derive(Debug, Subcommand)]
pub enum ValuesCommands {
    /// List all declared values
    List,
    /// Declare a new value
    Define {
        /// The value statement
        statement: String,
        /// Weight 1-10 (default: 7)
        #[arg(long, default_value = "7")]
        weight: i64,
        /// Scope: all | intents | commits | deploys
        #[arg(long, default_value = "all")]
        scope: String,
    },
    /// Deactivate a declared value by ID
    Remove { id: i64 },
    /// Update the weight of a declared value
    Weight { id: i64, weight: i64 },
}

#[derive(Debug, Subcommand)]
pub enum AlignCommands {
    /// Check alignment of a subject against declared values
    Check {
        /// Subject to check (e.g. intent name or description)
        subject: String,
    },
    /// Show behavioral drift report for the last 30 days
    Drift,
    /// Show weekly alignment report
    Report {
        /// Weeks ago (0 = current week)
        #[arg(long, default_value = "0")]
        weeks_ago: i64,
    },
}

#[derive(Debug, Subcommand)]
/// Engines subcommands
pub enum EnginesCommands {
    /// Show all engines and their sync state
    Status,
    /// Acknowledge engine upgrade and update contracts
    Sync {
        /// Engine name to synchronize
        engine: String,
    },
    /// Show recent cross-engine signals
    Signals,
    /// Verify all engines are consistent
    Check,
    /// Show engine upgrade history
    UpgradeLog,
    /// Process unconsumed signals and route reactions
    Process,
}

#[derive(Debug, Subcommand)]
pub enum EventsCommands {
    /// Show event log file status and size
    Status,
    /// Archive and compress old log files
    Archive,
    /// List events from today
    List,
    /// Events since a duration (e.g. 1h, 30m, 2d)
    Since { duration: String },
    /// Filter events by domain
    Filter { domain: String },
    /// Live event stream — watch events as they happen
    Watch,
    /// Emit a validated signal to events_v2
    EmitV2 {
        type_name: String,
        payload: String,
        #[arg(long)]
        caused_by: Option<i64>,
    },
    /// Replay signals from sequence range
    Replay { from_seq: i64, to_seq: i64 },
    /// Show causality chain for a signal
    Chain { seq: i64 },
    /// Show events_v2 status
    StatusV2,
}

#[derive(Subcommand)]
pub enum LedgerCommands {
    /// Event counts, domains, date range, and database stats
    Stats,
    /// Query events for a specific domain
    Query { domain: String },
    /// Export all events to JSON
    Export,
    /// Create database indexes for fast time-window queries
    Indexes,
}
#[derive(Subcommand)]
pub enum WhyCommands {
    /// Why did the system do what it did today?
    Summary,
    /// Why is health at its current level?
    Health,
    /// What has a specific domain been doing?
    Domain { domain: String },
    /// Visual topology — what apps and workspaces were active today?
    Visual,
    /// Attention analysis — focus quality and fragmentation?
    Attention,
    /// Health trajectory since a specific date (YYYY-MM-DD)
    HealthSince { since: String },
    /// What events in a domain preceded health changes?
    Causal { domain: String },
    /// Full causal chain for last health drop
    Chain,
    /// Correlate two domains — find patterns between them
    Correlate { domain_a: String, domain_b: String },
    /// Proactive suggestions based on current state and learned patterns
    Suggest,
    /// Visual workspace activity — what drove workspace switches?
    Workspace,
    /// Focus quality — deep focus vs fragmentation over time
    Focus,
}

#[derive(Subcommand)]
pub enum SimulateCommands {
    /// Predict health after pending changes — no writes
    Doctor,
    /// Simulate risk for a planned scenario using decision history
    Scenario {
        /// Description of the planned scenario
        description: String,
    },
}

#[derive(Subcommand)]
pub enum DelegateCommands {
    /// Simulate a delegation action without executing
    Simulate {
        /// Action to simulate (e.g. "restart zero-daemon")
        action: String,
    },
    /// List all trust contracts and their status
    Contracts,
    /// Show delegation simulation history
    History,
    /// Show simulation accuracy over time
    Accuracy,
    /// Suspend all delegation instantly
    Suspend,
    /// Activate a contract after gate is met
    Activate {
        /// Contract name to activate
        contract: String,
    },
    /// Show counterfactual comparison log
    Counterfactuals,
    /// Log a counterfactual (proposed vs actual action)
    LogCounterfactual {
        /// What the system proposed
        proposed: String,
        /// What you actually did
        human: String,
        /// Did the actions match?
        matched: bool,
        /// Predicted confidence (0.0-1.0)
        confidence: f64,
    },
    /// Three-dimensional accuracy report
    AccuracyReport,
}
#[derive(Subcommand)]
pub enum TraceCommands {
    /// Show last 10 events with full detail
    Last,
    /// Show full trace for a specific domain
    Domain { domain: String },
}

#[derive(Subcommand)]
pub enum PluginCommands {
    /// List all registered plugins
    List,
    /// Register a plugin
    Add {
        /// Plugin name (e.g. zero-git)
        name: String,
    },
    /// Remove a plugin from registry
    Remove {
        /// Plugin name
        name: String,
    },
    /// Show plugin status
    Status {
        /// Plugin name
        name: String,
    },
}

#[derive(Subcommand)]
pub enum CheckpointCommands {
    /// Report the last checkpoint with 95%+ health. Writes nothing.
    LastGood,
    /// Create a named checkpoint of current system state
    Create {
        /// Checkpoint name (e.g. pre-update, pre-release)
        name: String,
        /// Optional notes about this checkpoint
        #[arg(short, long)]
        notes: Option<String>,
    },
    /// List all checkpoints
    List,
    /// Show what changed since a checkpoint
    Diff {
        /// Checkpoint name
        name: String,
    },
}

#[derive(Subcommand)]
pub enum DecisionCommands {
    /// Record a new decision with context snapshot
    Record {
        /// Description of the decision being made
        description: String,
        /// Related intent ID (e.g. INT-109)
        #[arg(short, long)]
        intent: Option<String>,
    },
    /// Record the outcome of a decision
    Outcome {
        /// Decision ID (e.g. DEC-001)
        id: String,
        /// Outcome: success, partial, failure, unknown
        result: String,
        /// Optional notes about the outcome
        #[arg(short, long)]
        notes: Option<String>,
    },
    /// List recorded decisions
    List {
        /// Show only decisions without outcomes
        #[arg(long)]
        open: bool,
    },
    /// View hindsight summary of all decisions
    Hindsight,
    /// Show full detail for a specific decision
    Show {
        /// Decision ID (e.g. DEC-001)
        id: String,
    },
    /// Correlation stats across all decisions
    Stats,
    /// Judgment advisory for current state
    Advise {
        /// Optional planned decision to evaluate
        decision: Option<String>,
    },
    /// Auto-derived heuristics from decision corpus
    Heuristics {
        /// Filter by domain
        #[arg(short, long)]
        domain: Option<String>,
    },
    /// Human-readable lessons summary
    Lessons,
    /// 30-day narrative of computing life
    Story,
    /// Detect repeating decision patterns
    Patterns,
    /// Detect decisions requiring repeated corrections
    Friction,
    /// Detect architectural reversals in decision history
    Reversal,
}

#[derive(Subcommand)]
pub enum AuditCommands {
    /// Score all tools — full intelligence report
    Scan,
    /// Deep audit of a specific tool
    Show { tool: String },
    /// Tools below health threshold
    Stale,
    /// Tools missing documentation
    Coverage,
    /// Show deferral ledger (INT-341)
    Deferral {
        #[arg(long, default_value = "false")]
        flag_old: bool,
    },
}

#[derive(Subcommand)]
pub enum AnomalyCommands {
    /// Detect unexpected system changes
    Scan,
    /// Show anomaly detection history
    History,
    /// Surface high-severity anomalies
    Alert,
}

#[derive(Subcommand)]
pub enum BootstrapCommands {
    /// Generate reconstruction plan
    Plan,
    /// Verify current state consistency
    Verify,
    /// Show what diverged from canonical state
    Diff,
}

#[derive(Subcommand)]
pub enum DepsCommands {
    /// Visual dependency map of all Project 0 tools
    Graph,
    /// Which dependencies carry the most risk?
    Risk,
    /// Cross-reference deps with decision history
    Audit,
    /// Show ordered deployment plan for a tool and its dependencies
    Plan { tool: String },
    /// Show tools blocked by unresolved depends_on declarations
    Blocked,
}

#[derive(Debug, clap::Subcommand)]
pub enum GoalsCommands {
    /// List all active goals
    List,
    /// Generate new goals from current evidence
    Generate,
    /// Ranked goal list with reasoning
    Priority,
    /// Accept a goal — becomes an intent record
    Accept {
        /// Goal ID (e.g. GOAL-001)
        id: String,
    },
    /// Reject a goal — logged with reason
    Reject {
        /// Goal ID
        id: String,
    },
    /// Show detail for a specific goal
    Show {
        /// Goal ID
        id: String,
    },
}

#[derive(Debug, Clone, clap::Subcommand)]
pub enum StressCommands {
    /// Event storm — inject 500 events, verify no corruption
    Events,
    /// Prediction under load — all 9 predict commands
    Predict,
    /// Reaction integrity — cooldowns and history
    React,
    /// Health trajectory integrity
    Health,
    /// Intent velocity accuracy
    Intents,
    /// Full stress report — run all tests
    Report,
    /// Chaos health report — all 5 scenarios
    HealthReport,
    /// Scenario 1 — sudden health drop
    Scenario1,
    /// Scenario 2 — slow decline detection
    Scenario2,
    /// Scenario 3 — recovery verification
    Scenario3,
    /// Scenario 4 — false alarm resistance
    Scenario4,
}

#[derive(Debug, Clone, clap::Subcommand)]
pub enum PredictCommands {
    Sessions,
    Cadence,
    Health,
    Decline,
    /// Estimated completion dates for planned intents
    Intents,
    /// What intent is most likely to ship next
    Next,
    /// Coupling forecast — which domains will hit critical coupling
    Coupling,
    /// File churn prediction — highest risk files
    Churn,
    /// Prediction confidence and accuracy tracking
    Accuracy,
    /// Verify a prediction as correct or incorrect
    Verify {
        /// Prediction ID
        id: String,
        /// Was the prediction correct?
        #[arg(long)]
        correct: bool,
    },
    /// Explain why an intent is or is not predicted
    Why {
        id: String,
    },
    /// Cross-session pattern analysis
    #[command(name = "cross-session")]
    CrossSession,
    /// Memory decay — prune stale state.db entries
    #[command(name = "memory-decay")]
    MemoryDecay {
        /// Actually apply the decay
        #[arg(long)]
        apply: bool,
    },
}

#[derive(Debug, clap::Subcommand)]
pub enum ReactCommands {
    /// List all reaction rules and their cooldown status
    List,
    /// Show full rule registry with TOML overrides applied
    Rules,
    /// Evaluate all rules now and surface any reactions
    Run,
    /// Show log of all triggered reactions
    History,
    /// Explain why a specific reaction fired
    Explain {
        /// Reaction ID (e.g. 1, 2, 3)
        id: String,
    },
    /// Show active cooldown timers
    Discipline,
    /// Enable a reaction rule
    Enable {
        /// Rule ID (e.g. health.advisory)
        id: String,
    },
    /// Disable a reaction rule
    Disable {
        /// Rule ID (e.g. health.advisory)
        id: String,
    },
    /// Show current reaction boundary gates and health status
    Bounds,
    /// Audit all rules against current boundaries and goals
    Audit,
    /// Show today's reaction narrative as a story
    Story,
    /// Show batched coalescing signal groups
    Coalesce,
    /// Show discipline config — decay, coalesce, escalate settings
    DisciplineShow,
    /// Add a custom reaction rule
    Add {
        /// Rule ID (e.g. git.commit_streak)
        id: String,
        /// Description of what this rule detects
        description: String,
        /// Priority: 1=high 2=medium 3=low
        #[arg(default_value = "3")]
        priority: u8,
        /// Cooldown in minutes
        #[arg(default_value = "60")]
        cooldown_m: i64,
    },
}

#[derive(Debug, clap::Subcommand)]
pub enum PlanCommands {
    /// Generate a task plan for an accepted goal
    Generate {
        /// Goal ID (e.g. GOAL-001)
        goal_id: String,
    },
    /// Review a plan in full
    Review {
        /// Plan ID (e.g. PLAN-001)
        id: String,
    },
    /// Simulate plan execution — risk analysis via scenario engine
    Simulate {
        /// Plan ID (e.g. PLAN-001)
        id: String,
    },
    /// List all plans
    List,
}

#[derive(Debug, clap::Subcommand)]
pub enum TradeoffCommands {
    /// Analyze competing values for a decision
    Analyze {
        /// Decision or change to analyze (e.g. "add a password manager")
        decision: String,
    },
    /// Show past tradeoff analyses
    History,
    /// Current system balance across all four axes
    Balance,
}

#[derive(Debug, clap::Subcommand)]
pub enum PrioritizeCommands {
    /// Rerank all goals given current state
    Run,
    /// Explain why goals are ranked as they are
    Explain,
}

#[derive(Debug, clap::Subcommand)]
pub enum AutobiographyCommands {
    /// Narrate Project 0's goal history
    Narrate {
        /// Filter by version (e.g. 11.1.0)
        version: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum EvolutionCommands {
    /// Architecture map — domain structure, file counts, coupling index
    Map,
    /// Tools usage analysis — roster, age, lifecycle stage
    Tools,
    /// Architecture suggestions based on coupling, churn and tool data
    Suggest,
    /// Generate a formal evolution proposal from suggestions
    EvolvePropose,
    /// List all evolution proposals
    EvolveList,
    /// Accept a proposal — creates an intent record
    EvolveAccept {
        /// Proposal ID (e.g. PROP-001)
        id: String,
    },
    /// Reject a proposal — logged with reason
    EvolveReject {
        /// Proposal ID (e.g. PROP-001)
        id: String,
    },
    /// Simulate an architectural change — what would break?
    FutureSim {
        /// Description of the change to simulate
        change: String,
    },
    /// Risk analysis for a proposed architectural change
    FutureRisk {
        /// Description of the change
        change: String,
    },
    /// Impact analysis — which domains/tools are affected?
    FutureImpact {
        /// Description of the change
        change: String,
    },
}

#[derive(Debug, clap::Subcommand)]
pub enum StrategyCommands {
    /// What needs attention this session?
    Now,
    /// What should the next 7 days focus on?
    Week,
    /// The 90-day arc toward Friday
    Quarter,
    /// Optimal path to achieve a goal
    Sequence {
        /// Goal ID (e.g. GOAL-001)
        goal_id: String,
    },
    /// What is blocking the most progress?
    Unblock,
    /// What do we give up to do this action now?
    Tradeoff {
        /// The action to analyze
        action: String,
    },
    /// Which intents are pulling in opposite directions?
    Conflicts,
    /// Is the current work plan internally consistent?
    Coherence,
    /// Can these two goals be pursued together?
    Merge {
        /// First goal ID
        goal1: String,
        /// Second goal ID
        goal2: String,
    },
    /// How close is Project 0 to Friday-level capability?
    FridayReadiness,
    /// What evidence would justify more autonomy?
    Trust,
    /// What capabilities are missing for full Friday?
    Gap,
    /// Past strategies and did they help?
    History,
    /// Record outcome of a strategy
    Learn {
        /// Strategy ID or description
        strategy_id: String,
        /// Outcome: yes/no/worked/failed
        outcome: String,
    },
    /// What worked, what didn't?
    Review,
    /// What should I work on next? (INT-181)
    Next {
        /// List all ranked intents instead of top recommendation
        #[arg(long)]
        list: bool,
        /// Explain why a specific intent is ranked where it is
        #[arg(long)]
        why: Option<String>,
    },
    /// Ordered work queue for next 5 sessions (INT-181)
    Queue,
    /// What is blocking the most planned intents? (INT-181)
    Blockers,
}

#[derive(Debug, clap::Subcommand)]
pub enum GenealogyCommands {
    /// Show lineage of a specific intent
    Show {
        /// Intent ID (e.g. 148)
        id: String,
    },
    /// Show full intent family tree
    Tree,
    /// Show founding intents with no ancestors
    Roots,
    /// Show full context for a commit hash (INT-312)
    Commit {
        /// Commit hash (first 7+ chars)
        hash: String,
    },
    /// Show all commits made while an intent was active (INT-312)
    Commits {
        /// Intent ID (e.g. 312)
        id: String,
    },
    /// Search commit genealogy by term (INT-312)
    Search {
        /// Search term
        term: String,
    },
}

#[derive(Debug, clap::Subcommand)]
pub enum IntegrityCommands {
    /// Full integrity scan with repair options
    Run,
    /// Show current integrity status and pending proposals
    Status,
    /// Show history of integrity issues
    Log,
    /// Preview (--dry-run) or apply every pending proposal, and check each afterward
    Fix {
        #[arg(long)]
        dry_run: bool,
    },
    /// Apply a specific pending proposal by ID
    Apply { id: String },
    /// Auto-heal all safe integrity issues
    Heal {
        #[arg(long)]
        dry_run: bool,
    },
    /// Show integrity score trend over time
    Trend,
}
#[derive(Debug, clap::Subcommand)]
pub enum AutonomyCommands {
    /// List active mandates
    MandateList,
    /// Define a new mandate
    MandateSet { rule: String },
    /// Revoke a mandate by ID
    MandateRevoke { id: String },
    /// Revoke all mandates — return to manual mode
    MandateRevokeAll,
    /// Show pending autonomous actions
    Pending,
    /// Execute pending authorized actions
    Run,
    /// Show autonomy action log
    Log,
    /// Revert last autonomous action
    Revert,
    /// Show trust score
    TrustScore,
    /// Show trust history
    TrustHistory,
    /// Request expanded autonomy
    TrustExpand,
}

#[derive(Debug, Clone, clap::Subcommand)]
pub enum PartnerCommands {
    /// Project 0 proposes a new intent based on observed patterns
    Propose,
    /// Project 0 shares its opinion on an existing intent
    Discuss {
        /// Intent ID to discuss
        intent_id: String,
    },
    /// Project 0 respectfully pushes back on an intent
    Disagree {
        /// Intent ID to push back on
        intent_id: String,
    },
    /// Consult Project 0 before making a decision
    Consult {
        /// Question to ask Project 0
        question: String,
    },
    /// What has Project 0 learned about your work style?
    Reflect,
    /// What patterns define how you work?
    Pattern,
    /// How has the system grown over time?
    Growth,
    /// Show recent pushback moments
    Pushback,
    /// Project 0's view of the optimal path forward
    Roadmap,
    /// Why does Project 0 recommend this roadmap?
    RoadmapWhy,
    /// How does Project 0's roadmap differ from current plan?
    RoadmapDiff,
    /// Partner system status and readiness
    Status,
}
#[derive(Debug, clap::Subcommand)]
pub enum RegistryCommands {
    /// List all tools in the registry
    List,
    /// Show details for a specific tool
    Show {
        /// Tool name
        name: String,
    },
    /// Retire a tool — mark as retired, excluded from deploy and doctor
    Retire {
        /// Tool name
        name: String,
    },
    /// Unretire a tool — restore to active status
    Unretire {
        /// Tool name
        name: String,
    },
    /// Compare actual tool usage vs expected_usage
    RealityCheck,
}
#[derive(Debug, clap::Subcommand)]
pub enum DbCommands {
    /// Manual snapshot to timestamped file
    Backup,
    /// Restore from a backup snapshot
    Restore {
        /// Filename or path to restore from
        file: String,
    },
    /// Run integrity check
    Verify,
    /// Show db size, table counts, last backup
    Status,
    /// VACUUM to reclaim space
    Compact,
    /// Open state.db in the TUI browser (INT-342)
    Browse {
        /// Jump directly to this table
        table: Option<String>,
    },
}

#[cfg(test)]
mod intent_json_cli_tests {
    use super::{Cli, Commands, IntentCommands};
    use clap::Parser;

    /// INT-330. `--json` reaches list and show, and `panel` is its own command.
    #[test]
    fn list_and_show_take_json_and_panel_is_a_command() {
        let list = Cli::try_parse_from(["core", "intent", "list", "--json"]).expect("list --json");
        let list_json = matches!(
            list.command,
            Commands::Intent {
                command: IntentCommands::List { json: true, .. }
            }
        );
        assert!(list_json, "list --json did not set the flag");
        let show =
            Cli::try_parse_from(["core", "intent", "show", "330", "--json"]).expect("show --json");
        let show_json = matches!(
            show.command,
            Commands::Intent {
                command: IntentCommands::Show { json: true, .. }
            }
        );
        assert!(show_json, "show --json did not set the flag");
        let plain = Cli::try_parse_from(["core", "intent", "list"]).expect("list");
        let plain_off = matches!(
            plain.command,
            Commands::Intent {
                command: IntentCommands::List { json: false, .. }
            }
        );
        assert!(plain_off, "list without --json must keep json false");
        let panel = Cli::try_parse_from(["core", "intent", "panel"]).expect("panel");
        let is_panel = matches!(
            panel.command,
            Commands::Intent {
                command: IntentCommands::Panel
            }
        );
        assert!(is_panel, "intent panel was not the panel command");
    }
}

#[cfg(test)]
mod int358_fix_flag_tests {
    use super::{Cli, Commands, IntegrityCommands};
    use clap::Parser;

    /// INT-358. `fix` and `apply 7` already parse. `--dry-run` does not, yet.
    #[test]
    fn int358_fix_dry_run_flag_parses_and_fix_alone_still_does() {
        assert!(
            Cli::try_parse_from(["core", "integrity", "fix"]).is_ok(),
            "fix alone must still parse"
        );
        let apply = Cli::try_parse_from(["core", "integrity", "apply", "7"]);
        let apply_ok = matches!(
            apply.as_ref().map(|c| &c.command),
            Ok(Commands::Integrity {
                command: IntegrityCommands::Apply { id }
            }) if id == "7"
        );
        assert!(apply_ok, "apply 7 must still parse");
        assert!(
            Cli::try_parse_from(["core", "integrity", "fix", "--dry-run"]).is_ok(),
            "fix --dry-run must parse"
        );
    }
}

#[cfg(test)]
mod int359_park_flag_tests {
    use super::Cli;
    use clap::Parser;

    /// INT-359. Cancel and defer already parse. Park does not, yet.
    #[test]
    fn int359_park_parses_with_reason_and_park_alone_does_not() {
        assert!(
            Cli::try_parse_from(["core", "intent", "cancel", "181", "--reason", "x"]).is_ok(),
            "cancel --reason must still parse"
        );
        assert!(
            Cli::try_parse_from(["core", "intent", "defer", "181", "a note"]).is_ok(),
            "defer with a positional reason must still parse"
        );
        assert!(
            Cli::try_parse_from(["core", "intent", "park", "312"]).is_err(),
            "park alone must not parse"
        );
        assert!(
            Cli::try_parse_from([
                "core",
                "intent",
                "park",
                "312",
                "--reason",
                "taking a break"
            ])
            .is_ok(),
            "park --reason must parse"
        );
    }
}

/// INT-269 -- the fingerprint verbs. show never writes; record is the one writer.
#[derive(Debug, Subcommand)]
pub enum FingerprintCommands {
    /// Show the live fingerprint and compare it with the recorded one (writes nothing)
    Show,
    /// Record the live fingerprint as the expected one -- refuses if any input is missing
    Record,
}

#[cfg(test)]
mod int375_version_tests {
    use super::Cli;
    use clap::CommandFactory;

    /// INT-375: core --version and the version text agree and carry only the package version.
    #[test]
    fn the_long_version_is_the_package_version() {
        let cmd = Cli::command();
        assert_eq!(cmd.get_version(), Some(env!("CARGO_PKG_VERSION")));
        assert_eq!(cmd.get_long_version(), Some(env!("CARGO_PKG_VERSION")));
    }
}
