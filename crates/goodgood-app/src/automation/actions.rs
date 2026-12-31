//! Process action proposals an AI client may make: which targets and actions
//! are allowed, what the confirmation dialog shows, and how a proposal moves
//! from pending to approved, declined or expired.
//!
//! The host only proposes and records the user's decision. The bridge that
//! started with the AI client checks the target again and runs the action
//! with the client's own rights (`goodgood_core::actions`), never through an
//! elevated GoodGood or its privileged service.
//!
//! Everything the dialog shows about the process (name, path, publisher) is
//! read from GoodGood's snapshot. The AI client supplies only the action,
//! the PID and the reason text, which is flattened to one bounded plain line.

use goodgood_core::Snapshot;
use goodgood_core::actions;
use goodgood_core::process::ProcessRow;
use serde::{Deserialize, Serialize};

use super::protocol::{
    ACTION_REASON_MAX, DecisionOutcome, PROPOSAL_TTL_MS, ProcessAction, ProposalState,
    ProposalStatus, TargetIdentity,
};

/// How long a decided or expired proposal is kept for the bridge to read.
const KEEP_AFTER_EXPIRY_MS: i64 = 300_000;

/// The switches the settings page keeps in `preferences.json`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Switches {
    /// AI clients may query GoodGood at all.
    pub ai_access: bool,
    /// AI clients may propose efficiency, priority and affinity changes.
    pub process_settings: bool,
    /// AI clients may propose ending one process.
    pub terminate: bool,
}

/// What a proposal is checked against.
pub struct Context<'a> {
    pub snapshot: &'a Snapshot,
    pub switches: &'a Switches,
    /// Executable names the user asked GoodGood to keep out of AI actions.
    pub protected: &'a [String],
    /// The GoodGood instance answering, which never acts on itself.
    pub host_pid: u32,
    /// The `--mcp` bridge process asking.
    pub bridge_pid: u32,
    /// The AI client that started that bridge, when the sample names it.
    pub client_pid: Option<u32>,
    pub client_name: Option<String>,
}

/// Why a proposal was refused before the user saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rejected {
    /// A condition that may pass later (switches off, no sample yet, another
    /// proposal pending), rather than a request that makes no sense.
    pub unavailable: bool,
    pub message: String,
}

impl Rejected {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self {
            unavailable: false,
            message: message.into(),
        }
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self {
            unavailable: true,
            message: message.into(),
        }
    }
}

/// A processor set read from the target when the proposal was prepared.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CurrentAffinity {
    pub group: u16,
    pub mask: u64,
}

/// A checked proposal ready to be shown to the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub action: ProcessAction,
    pub target: TargetIdentity,
    pub publisher: Option<String>,
    pub reason: String,
    pub client: Option<String>,
    /// Values the target had when the proposal was prepared, when readable.
    pub current_efficiency: Option<bool>,
    pub current_priority: Option<i32>,
    pub current_affinity: Option<CurrentAffinity>,
}

/// What the interface receives to open its confirmation dialog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProposalPrompt {
    pub id: String,
    pub action: ProcessAction,
    pub pid: u32,
    pub name: String,
    pub path: String,
    pub publisher: Option<String>,
    pub client: Option<String>,
    pub reason: String,
    pub expires_in_ms: u64,
    /// Unix milliseconds, from the same clock the proposal store expires by.
    pub expires_at: i64,
    pub current_efficiency: Option<bool>,
    pub current_priority: Option<i32>,
    pub current_affinity: Option<CurrentAffinity>,
}

/// One proposal kept until the bridge has read its outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub id: String,
    pub action: ProcessAction,
    pub target: TargetIdentity,
    pub publisher: Option<String>,
    pub client: Option<String>,
    pub reason: String,
    pub created_at: i64,
    pub expires_at: i64,
    pub state: ProposalState,
    pub current_efficiency: Option<bool>,
    pub current_priority: Option<i32>,
    pub current_affinity: Option<CurrentAffinity>,
}

impl Proposal {
    pub fn prompt(&self) -> ProposalPrompt {
        ProposalPrompt {
            id: self.id.clone(),
            action: self.action.clone(),
            pid: self.target.pid,
            name: self.target.name.clone(),
            path: self.target.path.clone(),
            publisher: self.publisher.clone(),
            client: self.client.clone(),
            reason: self.reason.clone(),
            expires_in_ms: self.expires_at.saturating_sub(self.created_at).max(0) as u64,
            expires_at: self.expires_at,
            current_efficiency: self.current_efficiency,
            current_priority: self.current_priority,
            current_affinity: self.current_affinity,
        }
    }
}

/// The proposals of one GoodGood instance. Only one may wait for the user at
/// a time, so two confirmation dialogs never race for one decision path.
#[derive(Debug, Default)]
pub struct ProposalStore {
    proposals: Vec<Proposal>,
}

impl ProposalStore {
    pub const fn new() -> Self {
        Self {
            proposals: Vec::new(),
        }
    }

    pub fn propose(
        &mut self,
        prepared: Prepared,
        now: i64,
        id: String,
    ) -> Result<ProposalPrompt, Rejected> {
        self.expire(now);
        self.prune(now);
        if self
            .proposals
            .iter()
            .any(|proposal| proposal.state == ProposalState::Pending)
        {
            return Err(Rejected::unavailable(
                "Another process action proposal is already waiting for the user in GoodGood.",
            ));
        }
        let expires_at = now.saturating_add(PROPOSAL_TTL_MS as i64);
        let proposal = Proposal {
            id,
            action: prepared.action,
            target: prepared.target,
            publisher: prepared.publisher,
            client: prepared.client,
            reason: prepared.reason,
            created_at: now,
            expires_at,
            state: ProposalState::Pending,
            current_efficiency: prepared.current_efficiency,
            current_priority: prepared.current_priority,
            current_affinity: prepared.current_affinity,
        };
        let prompt = proposal.prompt();
        self.proposals.push(proposal);
        Ok(prompt)
    }

    /// The state the bridge polls for. An approved proposal carries the
    /// action and the identity the bridge checks again before acting.
    pub fn status(&mut self, id: &str, now: i64) -> Option<ProposalStatus> {
        self.expire(now);
        self.prune(now);
        let proposal = self.proposals.iter().find(|proposal| proposal.id == id)?;
        Some(match proposal.state {
            ProposalState::Approved => ProposalStatus {
                status: ProposalState::Approved,
                action: Some(proposal.action.clone()),
                target: Some(proposal.target.clone()),
            },
            state => ProposalStatus {
                status: state,
                action: None,
                target: None,
            },
        })
    }

    /// Records the user's answer. A decision for an expired or already decided
    /// proposal is ignored and changes nothing; the outcome says what was
    /// found so a late acceptance can be told apart from an accepted one.
    pub fn decide(&mut self, id: &str, accepted: bool, now: i64) -> DecisionOutcome {
        self.expire(now);
        let Some(proposal) = self.proposals.iter_mut().find(|proposal| proposal.id == id) else {
            return DecisionOutcome::Missing;
        };
        match proposal.state {
            ProposalState::Pending => {
                proposal.state = if accepted {
                    ProposalState::Approved
                } else {
                    ProposalState::Declined
                };
                if accepted {
                    DecisionOutcome::Approved
                } else {
                    DecisionOutcome::Declined
                }
            }
            ProposalState::Approved => DecisionOutcome::Approved,
            ProposalState::Declined => DecisionOutcome::Declined,
            ProposalState::Expired => DecisionOutcome::Expired,
        }
    }

    /// Expires every pending proposal at once, as when AI access turns off.
    pub fn cancel_pending(&mut self) {
        for proposal in &mut self.proposals {
            if proposal.state == ProposalState::Pending {
                proposal.state = ProposalState::Expired;
            }
        }
    }

    pub fn pending(&self) -> Option<&Proposal> {
        self.proposals
            .iter()
            .find(|proposal| proposal.state == ProposalState::Pending)
    }

    fn expire(&mut self, now: i64) {
        for proposal in &mut self.proposals {
            if proposal.state == ProposalState::Pending && now >= proposal.expires_at {
                proposal.state = ProposalState::Expired;
            }
        }
    }

    fn prune(&mut self, now: i64) {
        self.proposals.retain(|proposal| {
            proposal.state == ProposalState::Pending
                || now <= proposal.expires_at.saturating_add(KEEP_AFTER_EXPIRY_MS)
        });
    }
}

/// Checks a proposed action against GoodGood's snapshot and the user's
/// switches. Anything uncertain is refused.
pub fn prepare(
    pid: u32,
    action: ProcessAction,
    reason: &str,
    context: &Context<'_>,
) -> Result<Prepared, Rejected> {
    if !context.switches.ai_access {
        return Err(Rejected::unavailable(
            "AI access is turned off in GoodGood.",
        ));
    }
    match action {
        ProcessAction::Terminate => {
            if !context.switches.terminate {
                return Err(Rejected::unavailable(
                    "The user has not allowed AI clients to terminate processes. Turn that on in GoodGood under Settings > AI access.",
                ));
            }
        }
        _ => {
            if !context.switches.process_settings {
                return Err(Rejected::unavailable(
                    "The user has not allowed AI clients to change process settings. Turn that on in GoodGood under Settings > AI access.",
                ));
            }
        }
    }
    let reason = sanitize_reason(reason);
    if reason.is_empty() {
        return Err(Rejected::invalid("Provide a reason for the action."));
    }
    let row = context
        .snapshot
        .processes
        .iter()
        .find(|row| row.pid == pid)
        .ok_or_else(|| {
            Rejected::unavailable(format!(
                "No process {pid} was running at the latest sample."
            ))
        })?;
    if row.create_time <= 0 {
        return Err(Rejected::invalid(format!(
            "The start time of process {pid} is not known yet."
        )));
    }
    let path = row
        .path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .ok_or_else(|| {
            Rejected::invalid(format!("The file path of process {pid} is not known."))
        })?;
    if row.facts.elevated != Some(false) {
        return Err(Rejected::invalid(match row.facts.elevated {
            Some(true) => format!(
                "{} runs with administrator rights; the AI bridge cannot change it.",
                row.name
            ),
            _ => format!(
                "GoodGood could not check whether {} runs with administrator rights.",
                row.name
            ),
        }));
    }
    if pid == 0 || pid == 4 || pid == context.host_pid {
        return Err(Rejected::invalid(format!(
            "{} (PID {pid}) is protected from AI actions.",
            row.name
        )));
    }
    if pid == context.bridge_pid {
        return Err(Rejected::invalid(
            "The AI bridge process itself cannot be changed by a proposal.",
        ));
    }
    if context.client_pid == Some(pid) {
        return Err(Rejected::invalid(
            "The AI client that started the bridge cannot be changed by its own proposal.",
        ));
    }
    if actions::protected_image(row.name.as_ref()) {
        return Err(Rejected::invalid(format!(
            "{} is a protected Windows or GoodGood process.",
            row.name
        )));
    }
    if row.session_id == 0 {
        return Err(Rejected::invalid(format!(
            "{} runs as a service or system process in the services session.",
            row.name
        )));
    }
    if protected_by_policy(row, context.protected) {
        return Err(Rejected::invalid(format!(
            "{} is protected from AI actions (security software or the user's protected list).",
            row.name
        )));
    }
    if let ProcessAction::Affinity { mask, .. } = &action
        && *mask == 0
    {
        return Err(Rejected::invalid(
            "`mask` must name at least one processor.",
        ));
    }
    let publisher = row
        .company
        .as_deref()
        .map(str::trim)
        .filter(|company| !company.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            row.signature
                .as_ref()
                .filter(|signature| signature.state.verified())
                .and_then(|signature| signature.signer.as_deref())
                .map(str::to_owned)
        });
    Ok(Prepared {
        action,
        target: TargetIdentity {
            pid,
            create_time: row.create_time,
            path: path.to_owned(),
            name: row.name.to_string(),
        },
        publisher,
        reason,
        client: context.client_name.clone(),
        current_efficiency: (!row.counters_pending).then_some(row.efficiency),
        current_priority: (row.base_priority != 0).then_some(row.base_priority),
        current_affinity: None,
    })
}

fn plain_char(c: char) -> bool {
    !c.is_control()
        && !matches!(
            c,
            '\u{061c}'
                | '\u{200e}'
                | '\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
        )
}

/// Flattens an AI-written reason to one plain line of at most
/// [`ACTION_REASON_MAX`] characters: control and bidi formatting characters
/// become spaces, runs of whitespace collapse, and a longer text is cut with
/// an ellipsis.
pub fn sanitize_reason(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|c| if plain_char(c) { c } else { ' ' })
        .collect();
    let folded = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = folded.chars();
    let mut out: String = chars.by_ref().take(ACTION_REASON_MAX).collect();
    if chars.next().is_some() {
        out.pop();
        out.push('…');
    }
    out
}

/// Security software and images whose actions the user would not want an AI
/// client to trigger through the bridge.
const SECURITY_IMAGES: &[&str] = &[
    "msmpeng.exe",
    "msmpengcp.exe",
    "nissrv.exe",
    "securityhealthservice.exe",
    "securityhealthsystray.exe",
    "senseir.exe",
    "sensecncproxy.exe",
    "mssense.exe",
    "smartscreen.exe",
    "wdavdaemon.exe",
    "wdavdaemon_enterprise.exe",
    "msseces.exe",
    "avp.exe",
    "avpui.exe",
    "kavsvc.exe",
    "avastui.exe",
    "avastsvc.exe",
    "avgsvc.exe",
    "avgui.exe",
    "avguard.exe",
    "avira.exe",
    "ekrn.exe",
    "egui.exe",
    "bdagent.exe",
    "vsserv.exe",
    "mcshield.exe",
    "mfemms.exe",
    "mcafee.exe",
    "navapsvc.exe",
    "norton.exe",
    "ccsvchst.exe",
    "rtvscan.exe",
    "smc.exe",
    "tmntuf.exe",
    "pccntmon.exe",
    "pavsrvx86.exe",
    "sophosui.exe",
    "savservice.exe",
    "sophossps.exe",
    "360tray.exe",
    "360sd.exe",
    "zhudongfangyu.exe",
    "hipstray.exe",
    "wsctrl.exe",
    "hrsword.exe",
    "sysdiag.exe",
    "usysdiag.exe",
    "hipsdaemon.exe",
];

const SECURITY_PUBLISHERS: &[&str] = &[
    "kaspersky",
    "eset",
    "avast",
    "avg",
    "bitdefender",
    "malwarebytes",
    "symantec",
    "norton",
    "mcafee",
    "trend micro",
    "panda security",
    "f-secure",
    "sophos",
    "avira",
    "qihoo",
    "360 security",
    "huorong",
    "crowdstrike",
    "sentinelone",
    "carbon black",
];

const SECURITY_PATHS: &[&str] = &[
    r"\windows defender\",
    r"\windows\system32\securityhealth",
    r"\microsoft security client\",
    r"\kaspersky",
    r"\eset\",
    r"\avast",
    r"\avg\",
    r"\bitdefender",
    r"\malwarebytes",
    r"\norton",
    r"\mcafee",
    r"\trend micro",
    r"\sophos",
    r"\avira",
    r"\huorong",
    r"\crowdstrike",
    r"\sentinelone",
];

fn protected_by_policy(row: &ProcessRow, user_list: &[String]) -> bool {
    let name = row.name.to_lowercase();
    if SECURITY_IMAGES.contains(&name.as_str()) {
        return true;
    }
    if user_list
        .iter()
        .map(|entry| entry.trim().to_lowercase())
        .any(|entry| !entry.is_empty() && entry == name)
    {
        return true;
    }
    let publisher = row.company.as_deref().unwrap_or_default().to_lowercase();
    let signer = row
        .signature
        .as_ref()
        .filter(|signature| signature.state.verified())
        .and_then(|signature| signature.signer.as_deref())
        .unwrap_or_default()
        .to_lowercase();
    if SECURITY_PUBLISHERS
        .iter()
        .any(|vendor| publisher.contains(vendor) || signer.contains(vendor))
    {
        return true;
    }
    let path = row.path.as_deref().unwrap_or_default().to_lowercase();
    SECURITY_PATHS
        .iter()
        .any(|fragment| path.contains(fragment))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use goodgood_core::hardware::Hardware;
    use goodgood_core::process::ProcessRow;
    use goodgood_core::signatures::{Signature, State as SignatureState};
    use goodgood_core::system::SystemStats;

    use super::*;
    use crate::automation::protocol::{ActionPriority, DecisionOutcome, ProposalState};

    const NOW: i64 = 1_796_365_925_000;

    fn row(pid: u32, name: &str, path: &str) -> ProcessRow {
        ProcessRow {
            pid,
            ppid: 100,
            create_time: NOW - 60_000 + i64::from(pid),
            name: name.into(),
            path: Some(path.into()),
            company: Some("Example Corp".into()),
            facts: goodgood_core::process::Facts {
                elevated: Some(false),
                ..Default::default()
            },
            session_id: 1,
            ..Default::default()
        }
    }

    fn snapshot(processes: Vec<ProcessRow>) -> Snapshot {
        Snapshot {
            seq: 1,
            timestamp: NOW,
            system: SystemStats::default(),
            hardware: Hardware::default(),
            processes,
            sessions: Vec::new(),
            process_network: false,
            local_network: Default::default(),
        }
    }

    fn switches(all: bool) -> Switches {
        Switches {
            ai_access: all,
            process_settings: all,
            terminate: all,
        }
    }

    fn context<'a>(
        snapshot: &'a Snapshot,
        switches: &'a Switches,
        protected: &'a [String],
    ) -> Context<'a> {
        Context {
            snapshot,
            switches,
            protected,
            host_pid: 10,
            bridge_pid: 20,
            client_pid: Some(30),
            client_name: Some("Example Client".into()),
        }
    }

    fn efficiency() -> ProcessAction {
        ProcessAction::EfficiencyMode { enabled: true }
    }

    #[test]
    fn switches_and_ai_access_are_required_before_a_proposal() {
        let processes = vec![row(100, "app.exe", r"C:\Apps\app.exe")];
        let snapshot = snapshot(processes);
        // AI access itself is off.
        let off = Switches::default();
        let error = prepare(
            100,
            efficiency(),
            "save power",
            &context(&snapshot, &off, &[]),
        )
        .unwrap_err();
        assert!(error.unavailable);
        assert!(error.message.contains("AI access is turned off"));
        // AI access on, but the action's switch is still off.
        let only_access = Switches {
            ai_access: true,
            ..Default::default()
        };
        let error = prepare(
            100,
            efficiency(),
            "save power",
            &context(&snapshot, &only_access, &[]),
        )
        .unwrap_err();
        assert!(error.unavailable);
        assert!(error.message.contains("process settings"));
        let error = prepare(
            100,
            ProcessAction::Terminate,
            "stuck",
            &context(&snapshot, &only_access, &[]),
        )
        .unwrap_err();
        assert!(error.unavailable);
        assert!(error.message.contains("terminate"));
        // Termination does not need the settings switch, and vice versa.
        let only_terminate = Switches {
            ai_access: true,
            terminate: true,
            ..Default::default()
        };
        assert!(
            prepare(
                100,
                ProcessAction::Terminate,
                "stuck",
                &context(&snapshot, &only_terminate, &[])
            )
            .is_ok()
        );
        assert!(
            prepare(
                100,
                efficiency(),
                "save power",
                &context(&snapshot, &only_terminate, &[])
            )
            .is_err()
        );
    }

    #[test]
    fn targets_must_be_ordinary_user_processes() {
        let ordinary = row(100, "app.exe", r"C:\Apps\app.exe");
        let mut elevated = row(101, "elevated.exe", r"C:\Apps\elevated.exe");
        elevated.facts.elevated = Some(true);
        let mut unknown = row(102, "unknown.exe", r"C:\Apps\unknown.exe");
        unknown.facts.elevated = None;
        let explorer = row(103, "explorer.exe", r"C:\Windows\explorer.exe");
        let mut service = row(104, "service.exe", r"C:\Windows\svchost.exe");
        service.session_id = 0;
        let defender = row(
            105,
            "msmpeng.exe",
            r"C:\ProgramData\Microsoft\Windows Defender\msmpeng.exe",
        );
        let mut vendor = row(106, "vendor.exe", r"C:\Apps\vendor.exe");
        vendor.company = Some("Kaspersky Lab".into());
        let protected_row = row(107, "protected.exe", r"C:\Apps\protected.exe");
        let system = row(108, "system", r"C:\Windows\System32\ntoskrnl.exe");
        let goodgood = row(
            110,
            "goodgood.exe",
            r"C:\Program Files\GoodGood\goodgood.exe",
        );
        let host = row(10, "host.exe", r"C:\GoodGood\host.exe");
        let service_image = row(
            120,
            "goodgood-service-1-2.exe",
            r"C:\Program Files\GoodGood\goodgood-service-1-2.exe",
        );
        let client = row(30, "client.exe", r"C:\Apps\client.exe");
        let mut nopath = row(140, "nopath.exe", "");
        nopath.path = None;
        let mut notime = row(141, "notime.exe", r"C:\Apps\notime.exe");
        notime.create_time = 0;
        let mut bridge = row(
            20,
            "goodgood.exe",
            r"C:\Program Files\GoodGood\goodgood.exe",
        );
        bridge.ppid = 30;
        let snapshot = snapshot(vec![
            ordinary,
            elevated,
            unknown,
            explorer,
            service,
            defender,
            vendor,
            protected_row,
            system,
            goodgood,
            host,
            service_image,
            client,
            nopath,
            notime,
            bridge,
        ]);
        let switches = switches(true);
        let protected = vec!["Protected.exe".to_owned()];
        let ctx = context(&snapshot, &switches, &protected);

        for (pid, expected) in [
            (10, "protected"),
            (20, "bridge"),
            (30, "AI client"),
            (101, "administrator rights"),
            (102, "could not check"),
            (103, "protected Windows"),
            (104, "services session"),
            (105, "security software"),
            (106, "security software"),
            (107, "protected list"),
            (108, "protected Windows"),
            (110, "protected Windows"),
            (120, "protected Windows"),
            (140, "file path"),
            (141, "start time"),
            (999, "No process 999"),
        ] {
            let error = prepare(pid, efficiency(), "reason", &ctx).unwrap_err();
            assert!(
                error.message.contains(expected),
                "{pid}: {} ({expected})",
                error.message
            );
        }
        // The ordinary process is accepted with GoodGood's own values.
        let prepared = prepare(100, efficiency(), "save power", &ctx).unwrap();
        assert_eq!(prepared.target.pid, 100);
        assert_eq!(prepared.target.path, r"C:\Apps\app.exe");
        assert_eq!(prepared.target.name, "app.exe");
        assert_eq!(prepared.publisher.as_deref(), Some("Example Corp"));
        assert_eq!(prepared.client.as_deref(), Some("Example Client"));
        assert_eq!(prepared.reason, "save power");
    }

    #[test]
    fn a_proposal_carries_the_current_values_it_read() {
        let mut process = row(100, "app.exe", r"C:\Apps\app.exe");
        process.base_priority = 10;
        process.efficiency = true;
        let snap = snapshot(vec![process]);
        let switches = switches(true);
        let prepared = prepare(
            100,
            ProcessAction::Priority {
                priority: ActionPriority::High,
            },
            "keep it responsive",
            &context(&snap, &switches, &[]),
        )
        .unwrap();
        assert_eq!(prepared.current_priority, Some(10));
        assert_eq!(prepared.current_efficiency, Some(true));
        assert_eq!(prepared.current_affinity, None);
        let mut store = ProposalStore::new();
        let prompt = store.propose(prepared, NOW, "values".into()).unwrap();
        assert_eq!(prompt.current_priority, Some(10));
        assert_eq!(prompt.current_efficiency, Some(true));
        assert_eq!(prompt.current_affinity, None);
        assert_eq!(prompt.expires_at, NOW + PROPOSAL_TTL_MS as i64);
        let prompt_value = serde_json::to_value(&prompt).unwrap();
        assert_eq!(prompt_value["currentPriority"], 10);
        assert_eq!(prompt_value["currentEfficiency"], true);
        assert_eq!(prompt_value["expiresAt"], NOW + PROPOSAL_TTL_MS as i64);

        // A row still waiting for counters has no efficiency value to show.
        let mut pending = row(101, "pending.exe", r"C:\Apps\pending.exe");
        pending.counters_pending = true;
        pending.base_priority = 0;
        let snapshot = snapshot(vec![pending]);
        let prepared = prepare(
            101,
            efficiency(),
            "save power",
            &context(&snapshot, &switches, &[]),
        )
        .unwrap();
        assert_eq!(prepared.current_efficiency, None);
        assert_eq!(prepared.current_priority, None);
    }

    #[test]
    fn a_publisher_falls_back_to_a_verified_signer() {
        let mut process = row(100, "app.exe", r"C:\Apps\app.exe");
        process.company = None;
        process.signature = Some(Arc::new(Signature {
            state: SignatureState::Embedded,
            signer: Some("Example Signer".into()),
        }));
        let snapshot = snapshot(vec![process]);
        let switches = switches(true);
        let prepared = prepare(
            100,
            efficiency(),
            "save power",
            &context(&snapshot, &switches, &[]),
        )
        .unwrap();
        assert_eq!(prepared.publisher.as_deref(), Some("Example Signer"));
    }

    #[test]
    fn an_affinity_mask_names_at_least_one_processor() {
        let snapshot = snapshot(vec![row(100, "app.exe", r"C:\Apps\app.exe")]);
        let switches = switches(true);
        let ctx = context(&snapshot, &switches, &[]);
        assert!(
            prepare(
                100,
                ProcessAction::Affinity { group: 0, mask: 1 },
                "pin",
                &ctx
            )
            .is_ok()
        );
        let error = prepare(
            100,
            ProcessAction::Affinity { group: 0, mask: 0 },
            "pin",
            &ctx,
        )
        .unwrap_err();
        assert!(error.message.contains("mask"));
    }

    #[test]
    fn the_reason_is_flattened_to_one_bounded_plain_line() {
        let reason = "  Use\tless\u{0007} CPU \u{202e}now\r\nplease  ";
        assert_eq!(sanitize_reason(reason), "Use less CPU now please");
        assert_eq!(sanitize_reason(" \u{0001}\n "), "");
        let long = "x".repeat(ACTION_REASON_MAX + 10);
        let sanitized = sanitize_reason(&long);
        assert_eq!(sanitized.chars().count(), ACTION_REASON_MAX);
        assert!(sanitized.ends_with('…'));
        let snapshot = snapshot(vec![row(100, "app.exe", r"C:\Apps\app.exe")]);
        let switches = switches(true);
        let error = prepare(
            100,
            efficiency(),
            " \u{0000}\n",
            &context(&snapshot, &switches, &[]),
        )
        .unwrap_err();
        assert!(error.message.contains("reason"));
    }

    fn prepared() -> Prepared {
        let snapshot = snapshot(vec![row(100, "app.exe", r"C:\Apps\app.exe")]);
        let switches = switches(true);
        prepare(
            100,
            ProcessAction::Priority {
                priority: ActionPriority::High,
            },
            "Keep it responsive.",
            &context(&snapshot, &switches, &[]),
        )
        .unwrap()
    }

    #[test]
    fn a_proposal_is_approved_declined_or_expired_once() {
        let mut store = ProposalStore::new();
        let prompt = store.propose(prepared(), NOW, "one".into()).unwrap();
        assert_eq!(prompt.pid, 100);
        assert_eq!(prompt.expires_in_ms, PROPOSAL_TTL_MS);
        assert_eq!(prompt.expires_at, NOW + PROPOSAL_TTL_MS as i64);
        assert_eq!(prompt.current_efficiency, Some(false));
        assert_eq!(prompt.current_priority, None);
        assert_eq!(prompt.current_affinity, None);
        assert_eq!(
            store.status("one", NOW + 10).unwrap().status,
            ProposalState::Pending
        );
        assert!(store.status("one", NOW + 10).unwrap().target.is_none());
        // Another proposal waits while this one is pending.
        assert!(store.propose(prepared(), NOW + 11, "two".into()).is_err());
        assert_eq!(
            store.decide("one", true, NOW + 20),
            DecisionOutcome::Approved
        );
        // A second decision is ignored.
        assert_eq!(
            store.decide("one", false, NOW + 21),
            DecisionOutcome::Approved
        );
        let approved = store.status("one", NOW + 22).unwrap();
        assert_eq!(approved.status, ProposalState::Approved);
        assert_eq!(
            approved.action,
            Some(ProcessAction::Priority {
                priority: ActionPriority::High
            })
        );
        let target = approved.target.unwrap();
        assert_eq!(target.pid, 100);
        assert_eq!(target.path, r"C:\Apps\app.exe");
        assert_eq!(target.create_time, NOW - 60_000 + 100);

        let mut store = ProposalStore::new();
        store.propose(prepared(), NOW, "two".into()).unwrap();
        assert_eq!(
            store.decide("two", false, NOW + 1),
            DecisionOutcome::Declined
        );
        let declined = store.status("two", NOW + 2).unwrap();
        assert_eq!(declined.status, ProposalState::Declined);
        assert!(declined.action.is_none());

        // The TTL passes: it expires, and a late acceptance is ignored.
        let mut store = ProposalStore::new();
        store.propose(prepared(), NOW, "three".into()).unwrap();
        assert_eq!(
            store
                .status("three", NOW + PROPOSAL_TTL_MS as i64)
                .unwrap()
                .status,
            ProposalState::Expired
        );
        assert_eq!(
            store.decide("three", true, NOW + PROPOSAL_TTL_MS as i64 + 1),
            DecisionOutcome::Expired
        );
        let expired = store
            .status("three", NOW + PROPOSAL_TTL_MS as i64 + 2)
            .unwrap();
        assert_eq!(expired.status, ProposalState::Expired);
        assert!(expired.target.is_none());
        // A new proposal may follow once the old one expired.
        assert!(
            store
                .propose(prepared(), NOW + PROPOSAL_TTL_MS as i64 + 3, "four".into())
                .is_ok()
        );

        // Unknown ids have no status and cannot be decided.
        assert!(store.status("missing", NOW + 10).is_none());
        assert_eq!(
            store.decide("missing", true, NOW + 10),
            DecisionOutcome::Missing
        );
    }

    #[test]
    fn turning_ai_access_off_expires_waiting_proposals() {
        let mut store = ProposalStore::new();
        store.propose(prepared(), NOW, "one".into()).unwrap();
        assert!(store.pending().is_some());
        store.cancel_pending();
        assert!(store.pending().is_none());
        assert_eq!(
            store.status("one", NOW + 1).unwrap().status,
            ProposalState::Expired
        );
        assert_eq!(store.decide("one", true, NOW + 2), DecisionOutcome::Expired);
        // Older decided proposals are eventually dropped.
        assert!(
            store
                .status(
                    "one",
                    NOW + PROPOSAL_TTL_MS as i64 + KEEP_AFTER_EXPIRY_MS + 1
                )
                .is_none()
        );
    }
}
