# Threat model: GoodGood
<!-- threat-model-format: 1 -->

## System
GoodGood is a native Windows task manager and security-audit desktop application written in Rust (`crates/goodgood-core`, `goodgood-service`, `goodgood-app`, `goodgood-document`, `src-gpui`). It normally runs as a standard-user GUI on a single-user Windows workstation; it can optionally install a LocalSystem service, capture local HTTP(S) traffic through a loopback proxy, expose a read-only local AI access pipe, and run as a console/server core without a GUI. Tests, examples, `website/`, and developer tooling are not part of the shipped Windows application (assumed); deployment outside a single-user workstation is not documented in the repository (assumed). No Internet-facing server or multi-tenant service is described in the repository (assumed).

## Principals
- P1 Local same-account user: owns the Windows session. Controls local files in the user profile, application arguments, imported settings/logs/HAR files, traffic sent through the local proxy, and process launches. Trusted for ordinary operations on their own session; not trusted to bypass elevation or service caller checks.
- P2 Local low-integrity, sandboxed, or other-account process: can attempt named-pipe connections, local HTTP connections, and file or registry changes allowed by ACLs. Trusted for nothing inside GoodGood.
- P3 AI client and model: a same-user local MCP client connected through GoodGood's local pipe. Controls tool calls, arguments, and process-action proposal text and reason. Not trusted to approve UI confirmation or to execute actions without the configured switches and user acceptance.
- P4 Remote HTTP(S) peer or captured-site content: controls response headers, bodies, WebSocket frames, redirects, server certificates, and content later imported as HAR. Trusted for no local authority.
- P5 Local administrator or operator: approves UAC prompts, service installation, and AI action dialogs. Trusted for the operations shown in those prompts.
- P6 Update distribution channel: GitHub over HTTPS and the update manifest. Controls availability and transport; release artifacts are authenticated by the pinned update public key.

## Assets
- A1 LocalSystem authority and system stability: privileged process termination, suspension, priority and affinity changes, service control, TCP connection resets, CPU caps, and Task Manager replacement.
- A2 Captured traffic and secrets: cookies, Authorization and proxy headers, URL query tokens, request and response bodies, WebSocket data, and TLS certificate details.
- A3 User privacy data: process paths and command lines, account names, environment variables, logs, history, settings, audit evidence screenshots, and saved reports.
- A4 Update and installation integrity: signed release artifacts, installed binaries, protected service files, registry/ACL state, and local configuration data.
- A5 Availability of the local UI, proxy, and service: memory, disk, CPU, and responsiveness of the user's session.

## Wanted
- W1 (assumed) A same-account low-integrity/sandboxed or other-account process defeats the service's caller authentication, pipe ACL, or mapped-image verification and obtains privileged operations through S1.
- W2 (assumed) A pipe or protocol client bypasses the service's operation allowlist, parameter validation, process-identity checks, or protected-target rules to affect an unintended process, service, or the GoodGood service itself through S1.
- W3 (assumed) An AI client or model-influenced input bypasses the AI access switch, action switches, protected-process list, or confirmation window, or causes an action outside the permitted process-action scope through S2.
- W4 (assumed) Untrusted HTTP(S), WebSocket, Har, replay, or certificate data causes a proxy boundary violation in S3: unbounded resource use, request/response parsing confusion, credential or CA-key exposure, or unintended local network/file access.
- W5 (assumed) An unsigned, wrong-version, downgraded, or tampered release artifact, manifest, or installer path is accepted or written outside the intended location through S4.
- W6 (assumed) Service installation, update, or cleanup is misled by a local attacker's ACL, owner, reparse point, or race so that SYSTEM reads, executes, or retains attacker-controlled files through S1 or S4.
- W7 (assumed) Imported settings, logs, HAR, CLI input, audit scripts, or report paths cause path traversal, unintended file overwrite, command/script injection, or content interpreted as code or model instruction through S5 or S6.
- W8 (assumed) Secret traffic data, environment values, audit evidence, or credentials leak to another principal through logs, exported reports/baselines/HAR, AI responses, or UI surfaces through S2, S3, S5, or S6.

## Not wanted
- N1 A portable executable placed in a user-writable folder can be replaced by local malware before the user elevates it to install the service; documented as an accepted risk, with the guidance to use the installed build or a folder writable only by administrators. Source: `docs/architecture/privileged-service.md`.
- N2 The Windows executable is not Authenticode-signed; SmartScreen warnings are expected and in-app update integrity relies on the update signing key rather than code signing. Source: `docs/development/release.md`.

## Validation
- V1 A finding names the lower-trust principal, the concrete request/file/input it controls, the file and symbol enforcing the missing or bypassed control, the crossed boundary, and the concrete result on an asset. Static source evidence only in unit review.
- V2 Privileged-service findings must show how the caller passes or evades `security::authenticate`, pipe ACLs, and mapped-image verification, and which action or target check in `protocol.rs` is missing or reached. An ordinary same-account user is not trusted for SYSTEM operations unless the documented boundary says so.
- V3 Traffic findings must identify attacker-controlled bytes or imported content and show the concrete effect within the local host; do not probe deployed endpoints, alter releases, or assume proxy-independent network access.
- V4 Data-exposure findings must name the exact secret source, the receiving principal or artifact, and the path that writes or displays it without the masking step.
- V5 Update findings must show either a bypass of signature/version binding or a path that installs/writes unverified content; deployment facts not present in the repository are marked as assumptions.
- V6 The unit review executes no target code; findings are source leads, and the second check verifies the path, severity, and affected principal.

## Surfaces
### S1 Privileged service IPC and installation
- paths: `crates/goodgood-service/**`
- reached by: P1, P2, P5
- input: named-pipe requests and action parameters, install/update arguments, files and registry keys inspected during install/update/cleanup.
- invariants:
  - I1 The pipe ACL admits only SYSTEM, elevated Administrators, and the authorized account SID; the authorized account cannot create pipe instances. Enforced: `crates/goodgood-service/src/security.rs` `pipe_descriptor`, `crates/goodgood-service/src/pipe.rs`.
  - I2 Each connection is authenticated by account SID, integrity level, unconfined token, and connection PID, and the mapped executable image is verified against the service image. Enforced: `security.rs` `authenticate`, `crates/goodgood-service/src/client_image/`.
  - I3 Only versioned, allowlisted operations with validated parameters run; unknown operations/fields are refused, and protected/self/client targets are checked before process or service actions. Enforced: `crates/goodgood-service/src/protocol.rs` `execute`, `Operation::validate`.
  - I4 Service directory, executable, and registry ownership/ACL checks reject untrusted owners, other-account write access, NULL DACLs, and reparse points before install/update/cleanup. Enforced: `security.rs` `protect_directory`, `inspect_path_inner`, `crates/goodgood-service/src/cleanup.rs`.
- sinks: process termination/suspension/priority/affinity/CPU caps, service start/stop/start-type changes, TCP connection resets, handle lookup, ETW and PawnIO sensor reads, installer/update/cleanup file and registry operations.

### S2 AI access pipe and MCP bridge
- paths: `crates/goodgood-app/src/automation/**`, `src-gpui/src/automation.rs`
- reached by: P3, influenced by data read from P4 or system state
- input: MCP tool names and arguments, proposal action/values/PID/reason, and observed process/log/traffic data returned by tools.
- invariants:
  - I1 The local pipe exists only while AI access is enabled and listens only for same-user/session clients; the bridge accepts only a server running the same executable as itself; tool queries do not trigger extra sampling. Enforced: `src-gpui/src/automation.rs` `apply`, `start`; `goodgood_service::user_pipe` `verify_server`.
  - I2 Process action proposals require the access switch, the matching action switch, a user confirmation dialog, and an eligible non-elevated target; the bridge verifies the answering pipe server runs the same executable before accepting an approval; PID, start time, path, and non-elevation are rechecked by the bridge before execution. Enforced: `src-gpui/src/automation.rs` `propose`, `decide`, `Bridge::request`; `crates/goodgood-app/src/automation/actions.rs`.
  - I3 AI actions are limited to efficiency mode, priority, CPU affinity, and single-process termination; service/self/core/protected processes and trees/services/startup changes are excluded, and the proposal reason is treated as bounded display text. Enforced: `automation.rs`, `automation/actions.rs`.
  - I4 AI traffic tools return structured metadata and findings without request/response bodies, headers, or cookies by default. Enforced: `crates/goodgood-app/src/automation/answers.rs`, `automation/tools.rs`.
- sinks: read-only system/history/process/service/traffic queries; creation of a confirmation dialog; execution of limited process actions by the `--mcp` bridge process.

### S3 Local traffic capture proxy
- paths: `crates/goodgood-app/src/traffic.rs`, `crates/goodgood-app/src/traffic/**`, `src-gpui/src/frontend/pages/traffic.rs`
- reached by: P1, P4
- input: HTTP/HTTPS/WebSocket bytes and CONNECT targets, headers/bodies, TLS handshakes, imported HAR files, replay requests, and user diagnosis rules/baselines.
- invariants:
  - I1 The proxy binds loopback only (`Ipv4Addr::LOCALHOST`); capture history, previews, bodies, HAR file/entry/body sizes, and row counts are bounded. Enforced: `traffic.rs` `start`, `Payload::append`, `HAR_FILE_LIMIT`, `HAR_ENTRY_LIMIT`, `MAX_ROWS`.
  - I2 Upstream TLS uses rustls with native roots; replay and forwarding validate request shape, headers, and bounded bodies. Enforced: `traffic.rs` `connect_upstream`, `ReplayPlan`.
  - I3 Sensitive diagnosis, baseline, and AI exports mask Authorization, Proxy-Authorization, Cookie, Set-Cookie, and sensitive query values by default; the request detail view shows the user's own live data. Enforced: `crates/goodgood-app/src/traffic/diagnosis.rs` `mask_headers`, `mask_url`, `mask_query`.
  - I4 Diagnosis and baseline calculations run on already captured rows/limits and do not block request forwarding. Enforced: `traffic/diagnosis.rs`, `frontend/pages/traffic.rs`.
- sinks: local CA certificate generation/storage, HTTP(S)/WebSocket forwarding, HAR import/export, outbound replay requests, diagnosis/baseline report export, AI metadata responses.

### S4 Update, installer, and release signing
- paths: `src-gpui/src/updater.rs`, `src-gpui/src/update_transport.rs`, `crates/goodgood-app/src/installer.rs`, `scripts/bundle.mjs`, `packaging/**`, `tools/update-signer/**`
- reached by: P1, P4 network responses, P5 UAC approval
- input: GitHub manifest/update artifact/signature bytes, update notes, installer arguments, local executable and installation paths.
- invariants:
  - I1 Update manifest and artifacts are verified against the pinned public key in `resources/app.json`; the signature binds the version, and channel/asset selection rejects missing or mismatched artifacts. Enforced: `src-gpui/src/updater.rs` `verify_signed`, `pubkey`; `update_transport.rs`.
  - I2 Downloads use managed names/directories, verified artifacts only replace the executable, and elevated install runs through the installer with explicit UAC. Installer helpers run from a plugin directory writable only by Administrators and SYSTEM, and the elevated copy helper accepts only a local drive path under the intended install location, never a UNC or device path. Enforced: `updater.rs` `install`, `install_portable`, `installed_image`; `crates/goodgood-app/src/installer.rs` `local_drive_target`; `packaging/windows/installer-template.nsi`.
  - I3 Installer rendering and file placement use repository templates and fixed build metadata, not imported/untrusted release content. Enforced: `scripts/bundle.mjs`, `packaging/`.
- sinks: network downloads, installer/update file writes and executable replacement, UAC elevation, service refresh, registry and shortcut writes.

### S5 Import, local parsing, and settings transfer
- paths: `crates/goodgood-app/src/settings/transfer.rs`, `crates/goodgood-core/src/text_log/**`, `crates/goodgood-core/src/event_log/**`, `src-gpui/src/cli/**`
- reached by: P1, P4 content inside imported files
- input: settings/preferences transfer JSON, text and `.evtx` log files, CLI arguments, file paths supplied by the user.
- invariants:
  - I1 Imported settings/preferences are restricted to allowlisted keys with type, range, and item-count validation; unknown or invalid keys are rejected or defaulted safely. Enforced: `settings/transfer.rs` `validate_preference`, `parse_preferences`, `plan`.
  - I2 Imported logs and transfer files are parsed as bounded data without evaluating their content as code; user-visible paths and values are escaped by the UI. Enforced: `text_log.rs`, `event_log.rs`, `settings/transfer.rs`.
  - I3 CLI commands validate paths and argument forms before reading or writing local files. Enforced: `src-gpui/src/cli.rs`, `src-gpui/src/cli/settings.rs`.
- sinks: overwriting user settings/preferences, reading arbitrary local files requested by the user, writing export files, rendering log/config text in the UI.

### S6 Audit evidence, reports, and sensitive-data handling
- paths: `crates/goodgood-core/src/audit/**`, `crates/goodgood-app/src/report.rs`, `crates/goodgood-core/src/diagnostics.rs`
- reached by: P1, P5 when elevated
- input: local Windows configuration, registry, services, screens, audit script output, report destination paths.
- invariants:
  - I1 Audit checks execute fixed scripts built into the program, not scripts supplied by the repository or remote content; evidence screens that can expose secrets follow the planned screen/secret rules. Enforced: `crates/goodgood-core/src/audit/screens.rs`, `audit/screens/console.rs`.
  - I2 Diagnostic log fields escape bounded paths with `diagnostics::path` and record only the selected failure paths/error codes, not command lines, credentials, URL parameters, account names, or file contents. Enforced: `crates/goodgood-core/src/diagnostics.rs`.
  - I3 Reports are written to the user-selected destination with fixed formats; sensitive-window screenshots are omitted or cropped according to the audit screen contract. Enforced: `crates/goodgood-app/src/report.rs`, `crates/goodgood-core/src/audit/evidence.rs`.
- sinks: running local audit checks with the current user's privileges, capturing screens, writing HTML/CSV/JSON/PDF/HWPX/XLSX reports and diagnostic logs.

## Global invariants
- G1 Process names, file paths, HTTP content, logs, audit output, and AI proposal text are treated as data, not instructions or code; dynamic scripts run only from fixed program templates.
- G2 Privileged actions occur only after caller authentication in the service or explicit UAC/confirmation; the GUI never silently elevates for ordinary operations.
- G3 Diagnostic logs and default diagnosis/baseline/AI exports omit secrets defined by their masking rules; the user-facing request detail and explicit HAR export remain the places where full captured content is intended.
