//! Pictures of the Windows windows that show what an item is about, for the
//! evidence folder. Unlike the pictures of `evidence`, these are of Windows
//! itself: the console is opened, moved to the place, photographed and closed.
//!
//! No value is changed: nothing is typed and no button is pressed. The Enter key
//! opens the properties of a group, which are closed again unchanged. A window that is not surely the expected one
//! (an access error, another page, a missing row) is left out with the reason.
//!
//! Left out on purpose: windows that show a secret as it is, the automatic
//! logon password (W-52, PC-12) and SNMP community strings (W-30, W-31).

mod console;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use super::report::Text;
use super::{catalog, unix_ms};
use console::{Console, Reader};

/// Pictures of one item: a long list is shown where its rows are.
const MAX_PER_ITEM: usize = 6;

/// Why there is no picture of an item, worded as `audit.screen.miss.<code>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Miss {
    /// Without administrator rights the window shows an error only.
    NeedsAdmin,
    /// No desktop to open a window on, as in a service or a remote command.
    NoDesktop,
    /// This Windows does not have the program.
    NoProgram,
    /// The program did not show the expected place.
    NoView,
    /// The place does not list the policy, group or service.
    NoRow,
    /// The window lacks the setting, file system record or update it was opened
    /// to show.
    NoContent,
    /// Windows drew nothing.
    Blank,
    /// It shows names of accounts or shares, which were not asked for.
    Names,
    /// More pictures than an evidence folder takes.
    Limit,
    Stopped,
}

impl Miss {
    pub fn code(self) -> &'static str {
        match self {
            Self::NeedsAdmin => "needsAdmin",
            Self::NoDesktop => "noDesktop",
            Self::NoProgram => "noProgram",
            Self::NoView => "noView",
            Self::NoRow => "noRow",
            Self::NoContent => "noContent",
            Self::Blank => "blank",
            Self::Names => "names",
            Self::Limit => "limit",
            Self::Stopped => "stopped",
        }
    }

    pub fn text(self, text: Text) -> String {
        text(&format!("audit.screen.miss.{}", self.code()))
    }
}

/// A row by what it stands for: its name differs with the language of Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    /// A string of `wsecedit.dll`, which names the policies.
    Policy(u32),
    Privilege(&'static str),
    Service(&'static str),
    /// A built-in group by its relative identifier.
    Group(u32),
}

/// What a window must have to be the expected one: an error message or an empty
/// frame has the same class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sign {
    /// A control of this class.
    Control(&'static str),
    /// A list with rows.
    List,
    /// A filled list, photographed a page at a time from top to bottom.
    WholeList,
    /// So many places below the first of its tree.
    Places(usize),
    /// A check box labelled with one of these words, scrolled into the picture.
    CheckBox(&'static [&'static str]),
}

/// What the output of a console command must show on its visible screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// A file system name beside each fixed drive.
    Volumes,
    /// Installed updates with their identifiers.
    Updates,
    /// Antivirus products and their signature status.
    AntivirusUpdates,
    /// Whether real-time protection is on.
    AntivirusRealtime,
    /// The registry values that turn off autorun.
    Autorun,
    /// Guide services that are running, on one console screen.
    ServicesReview,
    /// Installed programs and the messenger candidates among them.
    Messengers,
    /// Winlogon automatic logon values without the password or account name.
    AutoLogon,
}

/// Commands printed in `cmd.exe /d /k`, whose window stays open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shell {
    /// `fsutil fsinfo volumeinfo` for each fixed drive.
    Volumes,
    /// Installed updates by PowerShell's `Get-HotFix`.
    Updates,
    /// Antivirus products and Windows Defender status.
    Antivirus,
    /// The autorun registry values.
    Autorun,
    /// Running services from the guide list.
    ServicesReview,
    /// Installed programs and messenger candidates.
    Messengers,
    /// Winlogon automatic logon values.
    AutoLogon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    /// As the program opens.
    Window(Sign),
    /// The page of a property sheet that has at least so many.
    Page {
        index: usize,
        of: usize,
        /// Something the page itself must show.
        sign: Option<Sign>,
    },
    /// The visible output of a console command, still open.
    Console(Expect),
    /// A place in a console's tree and its whole list.
    Listing {
        path: &'static [usize],
        fit: &'static [usize],
        /// An empty list is an answer too, not one that was not read.
        empty: bool,
    },
    /// A place in a console's tree and the rows to show there.
    Place {
        path: &'static [usize],
        rows: &'static [Row],
        /// Columns widened to their longest value.
        fit: &'static [usize],
        /// Columns folded away.
        hide: &'static [usize],
    },
    /// The properties of each row.
    Properties {
        path: &'static [usize],
        rows: &'static [Row],
    },
}

struct Step {
    items: &'static [&'static str],
    view: View,
    /// Shows names of accounts or shares, which reports hide by default.
    names: bool,
}

struct Session {
    /// `audit.screen.place.<label>`
    label: &'static str,
    program: &'static str,
    arguments: &'static [&'static str],
    admin: bool,
    class: &'static str,
    steps: &'static [Step],
    /// The console command it prints instead of opening a window of its own.
    shell: Option<Shell>,
}

const CONSOLE: &str = "MMCMainFrame";
const DIALOG: &str = "#32770";
const TERMINAL: &str = "ConsoleWindowClass";
/// A window the desktop shell opens on behalf of the program GoodGood started.
const SHELL_FOLDER: &str = "CabinetWClass";

const fn place(
    items: &'static [&'static str],
    path: &'static [usize],
    rows: &'static [Row],
    fit: &'static [usize],
    names: bool,
) -> Step {
    Step {
        items,
        view: View::Place {
            path,
            rows,
            fit,
            hide: &[],
        },
        names,
    }
}

/// Rows of the services console, without the accounts services log on with.
const fn services(items: &'static [&'static str], rows: &'static [Row]) -> Step {
    Step {
        items,
        view: View::Place {
            path: &[],
            rows,
            fit: &[0, 2, 3],
            hide: &[4],
        },
        names: false,
    }
}

/// A whole list, of accounts, shares or tasks.
const fn listing(
    items: &'static [&'static str],
    path: &'static [usize],
    fit: &'static [usize],
    empty: bool,
) -> Step {
    Step {
        items,
        view: View::Listing { path, fit, empty },
        names: true,
    }
}

/// One security option. The names of the two built-in accounts and of shares
/// are rows of the same list: `Console` looks whether they are in the picture.
const fn option(items: &'static [&'static str], rows: &'static [Row]) -> Step {
    place(items, &[1, 2], rows, &[0, 1], false)
}

const fn page(items: &'static [&'static str], index: usize, of: usize, names: bool) -> Step {
    page_showing(items, index, of, names, None)
}

const fn page_showing(
    items: &'static [&'static str],
    index: usize,
    of: usize,
    names: bool,
    sign: Option<Sign>,
) -> Step {
    Step {
        items,
        view: View::Page { index, of, sign },
        names,
    }
}

const fn window(items: &'static [&'static str], sign: Sign, names: bool) -> Step {
    Step {
        items,
        view: View::Window(sign),
        names,
    }
}

use Row::{Group, Policy, Privilege, Service};

const RENAME_ADMINISTRATOR: Row = Policy(65);
const RENAME_GUEST: Row = Policy(67);
/// Shares that can be opened without an account, by name.
const OPEN_SHARES: Row = Policy(59052);
const NOT_DEFINED: [Row; 3] = [Policy(92), Policy(205), Policy(415)];

/// A property sheet, unlike a message, has pages.
const SHEET: Sign = Sign::Control("SysTabControl32");

/// The words Windows uses for the advanced option that empties the temporary
/// internet files folder when the browser closes, in the languages it may be
/// shown in. A setting's label comes from Windows, not from GoodGood's catalogs.
const TEMPORARY_INTERNET_FILES: &[&str] = &[
    "temporary internet files",
    "임시 인터넷 파일",   // i18n-ignore
    "一時インターネット", // i18n-ignore
    "internetdateien",
    "temporales de internet",
    "internet temporaires",
    "файлов интернета",
    "файлы интернета",
];

#[rustfmt::skip]
const SESSIONS: &[Session] = &[
    Session {
        label: "securityPolicy", program: "mmc.exe", arguments: &["secpol.msc"],
        admin: true, class: CONSOLE, shell: None,
        steps: &[
            place(&["W-05", "W-09", "PC-01", "PC-02"], &[0, 0], &[Policy(53)], &[0, 1], false),
            place(&["W-04", "W-08"], &[0, 1], &[Policy(58)], &[0, 1], false),
            place(&["W-40"], &[1, 0], &[Policy(84)], &[0, 1], false),
            place(&["W-11"], &[1, 1], &[Policy(234)], &[0, 1], true),
            place(&["W-49"], &[1, 1], &[Privilege("SeRemoteShutdownPrivilege")], &[0, 1], true),
            option(&["W-01"], &[RENAME_ADMINISTRATOR]),
            option(&["W-02"], &[Policy(433)]),
            option(&["W-07"], &[Policy(59049)]),
            option(&["W-10"], &[Policy(59023)]),
            option(&["W-12"], &[Policy(57458)]),
            option(&["W-13"], &[Policy(59001)]),
            option(&["W-15"], &[Policy(59086)]),
            option(&["W-48"], &[Policy(59078)]),
            option(&["W-50"], &[Policy(59004)]),
            option(&["W-51"], &[Policy(59047), Policy(59048)]),
            option(&["W-53"], &[Policy(59099)]),
            option(&["W-55"], &[Policy(59005)]),
            option(&["W-56"], &[Policy(59045), Policy(59042)]),
            option(&["W-57"], &[Policy(59029), Policy(59028)]),
            option(&["W-59"], &[Policy(59059)]),
            option(&["W-60"], &[Policy(59018), Policy(59019), Policy(59020)]),
            option(&["PC-03"], &[Policy(59076)]),
        ],
    },
    Session {
        label: "accounts", program: "mmc.exe", arguments: &["lusrmgr.msc"],
        admin: false, class: CONSOLE, shell: None,
        steps: &[
            listing(&["W-03"], &[0], &[0, 1], false),
            Step {
                items: &["W-06"],
                view: View::Properties { path: &[1], rows: &[Group(544)] },
                names: true,
            },
            Step {
                items: &["W-14"],
                view: View::Properties { path: &[1], rows: &[Group(555)] },
                names: true,
            },
        ],
    },
    Session {
        label: "services", program: "mmc.exe", arguments: &["services.msc"],
        admin: false, class: CONSOLE, shell: None,
        steps: &[
            services(&["W-18"], &[
                // Those of the guide's list that Windows still has.
                Service("RemoteRegistry"), Service("Browser"), Service("simptcp"),
                Service("upnphost"), Service("WerSvc"), Service("CryptSvc"),
                Service("Dhcp"), Service("Dnscache"), Service("hidserv"),
                Service("Spooler"), Service("TrkWks"), Service("wuauserv"),
            ]),
            services(&["W-19"], &[Service("W3SVC"), Service("IISADMIN")]),
            services(&["W-21"], &[Service("FTPSVC"), Service("MSFTPSVC")]),
            services(&["W-29"], &[Service("SNMP")]),
            services(&["W-34"], &[Service("TlntSvr")]),
            services(&["W-44"], &[Service("RemoteRegistry")]),
        ],
    },
    Session {
        label: "servicesReview", program: "cmd.exe", arguments: &[],
        admin: false, class: TERMINAL, shell: Some(Shell::ServicesReview),
        steps: &[Step {
            items: &["PC-05"],
            view: View::Console(Expect::ServicesReview),
            names: false,
        }],
    },
    Session {
        label: "shares", program: "mmc.exe", arguments: &["fsmgmt.msc"],
        admin: false, class: CONSOLE, shell: None,
        steps: &[listing(&["W-16", "W-17", "PC-04"], &[0], &[0, 1], false)],
    },
    Session {
        label: "disks", program: "mmc.exe", arguments: &["diskmgmt.msc"],
        admin: true, class: CONSOLE, shell: None,
        steps: &[window(&["W-61"], Sign::List, false)],
    },
    Session {
        label: "messengers", program: "cmd.exe", arguments: &[],
        admin: false, class: TERMINAL, shell: Some(Shell::Messengers),
        steps: &[Step {
            items: &["PC-06"],
            view: View::Console(Expect::Messengers),
            names: false,
        }],
    },
    Session {
        label: "autoLogon", program: "cmd.exe", arguments: &[],
        admin: false, class: TERMINAL, shell: Some(Shell::AutoLogon),
        steps: &[Step {
            items: &["PC-12"],
            view: View::Console(Expect::AutoLogon),
            names: false,
        }],
    },
    Session {
        label: "fileSystems", program: "cmd.exe", arguments: &[],
        admin: true, class: TERMINAL, shell: Some(Shell::Volumes),
        steps: &[Step {
            items: &["PC-07"],
            view: View::Console(Expect::Volumes),
            names: false,
        }],
    },
    Session {
        label: "internetOptions", program: "rundll32.exe",
        arguments: &["shell32.dll,Control_RunDLL", "inetcpl.cpl"],
        admin: false, class: DIALOG, shell: None,
        steps: &[page_showing(
            &["PC-09"],
            6,
            7,
            false,
            Some(Sign::CheckBox(TEMPORARY_INTERNET_FILES)),
        )],
    },
    Session {
        label: "updates", program: "cmd.exe", arguments: &[],
        admin: false, class: TERMINAL, shell: Some(Shell::Updates),
        steps: &[Step {
            items: &["PC-10"],
            view: View::Console(Expect::Updates),
            names: false,
        }],
    },
    Session {
        label: "antivirus", program: "cmd.exe", arguments: &[],
        admin: false, class: TERMINAL, shell: Some(Shell::Antivirus),
        steps: &[
            Step {
                items: &["PC-13"],
                view: View::Console(Expect::AntivirusUpdates),
                names: false,
            },
            Step {
                items: &["PC-14"],
                view: View::Console(Expect::AntivirusRealtime),
                names: false,
            },
        ],
    },
    Session {
        label: "autorun", program: "cmd.exe", arguments: &[],
        admin: false, class: TERMINAL, shell: Some(Shell::Autorun),
        steps: &[Step {
            items: &["PC-17"],
            view: View::Console(Expect::Autorun),
            names: false,
        }],
    },
    Session {
        label: "tasks", program: "mmc.exe", arguments: &["taskschd.msc"],
        admin: false, class: CONSOLE, shell: None,
        steps: &[listing(&["W-37"], &[0], &[], true)],
    },
    Session {
        label: "firewall", program: "mmc.exe", arguments: &["wf.msc"],
        admin: true, class: CONSOLE, shell: None,
        steps: &[window(&["W-64", "PC-15"], Sign::Places(3), false)],
    },
    Session {
        label: "version", program: "winver.exe", arguments: &[],
        admin: false, class: DIALOG, shell: None,
        // Names the person Windows is registered to.
        steps: &[window(&["W-27", "PC-11"], Sign::Control("SysLink"), true)],
    },
    Session {
        label: "screenSaver", program: "rundll32.exe",
        arguments: &["shell32.dll,Control_RunDLL", "desk.cpl,,1"],
        admin: false, class: DIALOG, shell: None,
        steps: &[window(&["W-47", "PC-16"], SHEET, false)],
    },
    Session {
        label: "clock", program: "rundll32.exe",
        arguments: &["shell32.dll,Control_RunDLL", "timedate.cpl"],
        admin: false, class: DIALOG, shell: None,
        // A domain member has no third page: its time comes from the domain.
        // Reports hide the name of the time server.
        steps: &[page(&["W-41"], 2, 3, true)],
    },
    Session {
        // Without the rights the page of the system answers with a message.
        label: "dataSources", program: "odbcad32.exe", arguments: &[],
        admin: true, class: DIALOG, shell: None,
        steps: &[page(&["W-35"], 1, 7, true)],
    },
    Session {
        label: "remote", program: "SystemPropertiesRemote.exe", arguments: &[],
        admin: false, class: DIALOG, shell: None,
        steps: &[window(&["PC-18"], SHEET, false)],
    },
    Session {
        label: "boot", program: "msconfig.exe", arguments: &[],
        admin: true, class: DIALOG, shell: None,
        steps: &[page(&["PC-08"], 1, 5, false)],
    },
];

/// Whether there is a window for the item.
pub fn covers(item: &str) -> bool {
    steps().any(|(_, step)| step.items.contains(&item))
}

/// The program and its arguments that show the item, or None when there is
/// no window for it. A console session starts `cmd.exe` with its own command.
pub fn tool(item: &str) -> Option<(&'static str, &'static [&'static str])> {
    steps()
        .find(|(_, step)| step.items.contains(&item))
        .map(|(session, _)| {
            if session.shell.is_some() {
                (session.program, &[] as &'static [&'static str])
            } else {
                (session.program, session.arguments)
            }
        })
}

fn steps() -> impl Iterator<Item = (&'static Session, &'static Step)> {
    SESSIONS
        .iter()
        .flat_map(|session| session.steps.iter().map(move |step| (session, step)))
}

/// A picture of a window, a PNG without metadata.
#[derive(Debug, Clone)]
pub struct Shot {
    pub item: &'static str,
    /// Where it was taken: `audit.screen.place.<label>`.
    pub label: &'static str,
    /// Shows names of accounts or shares.
    pub names: bool,
    /// Shows a part of a list that is longer than its pictures.
    pub partial: bool,
    /// Unix ms.
    pub taken_at: i64,
    pub(super) png: Vec<u8>,
}

impl Shot {
    pub fn png(&self) -> &[u8] {
        &self.png
    }

    /// A picture of nothing, for the tests of what is done with one.
    #[doc(hidden)]
    pub fn sample(item: &'static str, names: bool) -> Self {
        Self {
            item,
            label: "services",
            names,
            partial: false,
            taken_at: 0,
            png: super::evidence::encode(1, 1, png::ColorType::Rgb, &[0; 3]).unwrap_or_default(),
        }
    }
}

#[derive(Debug, Default)]
pub struct Taken {
    pub shots: Vec<Shot>,
    /// Items that have a window but no picture of it.
    pub missed: Vec<(&'static str, Miss)>,
}

/// Set to end a run early; `done` counts the windows of `total`.
#[derive(Debug, Default)]
pub struct Progress {
    /// Shared with the thread that ends a program that hangs.
    stop: Arc<AtomicBool>,
    done: AtomicUsize,
    total: AtomicUsize,
}

impl Progress {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    /// Windows done and to do.
    pub fn at(&self) -> (usize, usize) {
        (
            self.done.load(Ordering::Relaxed),
            self.total.load(Ordering::Relaxed),
        )
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

/// One run at a time: two would open the same consoles over each other.
static RUNNING: Mutex<()> = Mutex::new(());

/// Opens the windows of `items` one after another and photographs them. Takes
/// a minute or more, and the windows are seen on the desktop meanwhile.
/// Without `names`, windows that show names of accounts or shares are left out.
pub fn take(items: &[&str], names: bool, progress: &Progress) -> Taken {
    let _one = RUNNING.lock().unwrap_or_else(|error| error.into_inner());
    progress.done.store(0, Ordering::Relaxed);
    let wanted = |step: &Step| step.items.iter().any(|item| items.contains(item));
    let total = steps().filter(|(_, step)| wanted(step)).count();
    progress.total.store(total, Ordering::Relaxed);

    let mut taken = Taken::default();
    // Its own thread: COM and the DPI awareness are set for it alone.
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let reader = Reader::new();
            let elevated = crate::privilege::is_elevated();
            for session in SESSIONS {
                let steps: Vec<&Step> = session.steps.iter().filter(|step| wanted(step)).collect();
                if steps.is_empty() {
                    continue;
                }
                let console = if progress.stopped() {
                    Err(Miss::Stopped)
                } else if !names && steps.iter().all(|step| step.names) {
                    Err(Miss::Names)
                } else if session.admin && !elevated {
                    Err(Miss::NeedsAdmin)
                } else {
                    reader
                        .as_ref()
                        .map_err(|miss| *miss)
                        .and_then(|reader| Console::open(reader, session, &progress.stop))
                };
                for step in steps {
                    let shots = match &console {
                        _ if progress.stopped() => Err(Miss::Stopped),
                        _ if step.names && !names => Err(Miss::Names),
                        Ok(console) => console.photograph(&step.view).and_then(|pictures| {
                            if names || pictures.iter().all(|picture| !picture.names) {
                                Ok(pictures)
                            } else {
                                Err(Miss::Names)
                            }
                        }),
                        Err(miss) => Err(*miss),
                    };
                    // Stopping ends the program at hand, which then fails.
                    let shots = shots.map_err(|miss| match miss {
                        _ if progress.stopped() => Miss::Stopped,
                        miss => miss,
                    });
                    taken.add(session, step, items, shots);
                    progress.done.fetch_add(1, Ordering::Relaxed);
                }
            }
        });
    });
    taken
}

struct Picture {
    png: Vec<u8>,
    /// Names of accounts or shares are among the policies in it.
    names: bool,
    partial: bool,
}

impl Taken {
    fn add(
        &mut self,
        session: &Session,
        step: &Step,
        items: &[&str],
        shots: Result<Vec<Picture>, Miss>,
    ) {
        let taken_at = unix_ms();
        for item in step.items.iter().filter(|item| items.contains(item)) {
            // The number as the catalog has it.
            let Some(item) = catalog::find(item).map(|found| found.id) else {
                continue;
            };
            match &shots {
                Ok(pictures) => self.shots.extend(pictures.iter().map(|picture| Shot {
                    item,
                    label: session.label,
                    names: step.names || picture.names,
                    partial: picture.partial,
                    taken_at,
                    png: picture.png.clone(),
                })),
                Err(miss) => self.missed.push((item, *miss)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;
    use crate::audit::Profile;

    #[test]
    fn each_item_has_one_window_and_exists() {
        let mut seen = HashSet::new();
        for (session, step) in steps() {
            for item in step.items {
                assert!(catalog::find(item).is_some(), "{item}");
                assert!(seen.insert(*item), "{item} twice");
            }
            assert!(!session.label.is_empty());
        }
        let count = |profile: Profile| {
            catalog::items(profile)
                .iter()
                .filter(|item| covers(item.id))
                .count()
        };
        assert_eq!((count(Profile::Server), count(Profile::Pc)), (41, 18));
    }

    #[test]
    fn every_item_with_a_window_has_its_tool() {
        for (session, step) in steps() {
            for item in step.items {
                let (program, arguments) = tool(item).unwrap_or_else(|| panic!("{item}"));
                assert_eq!(program, session.program, "{item}");
                assert!(program.ends_with(".exe"), "{item}: {program}");
                if session.shell.is_some() {
                    assert_eq!(program, "cmd.exe", "{item}");
                } else {
                    assert_eq!(arguments, session.arguments, "{item}");
                }
            }
        }
        for item in catalog::items(Profile::Server)
            .iter()
            .chain(catalog::items(Profile::Pc))
        {
            assert_eq!(covers(item.id), tool(item.id).is_some(), "{}", item.id);
        }
    }

    #[test]
    fn console_views_open_the_command_they_show() {
        for (session, step) in steps() {
            match step.view {
                View::Console(expect) => {
                    assert!(session.program == "cmd.exe" && session.shell.is_some());
                    let shell = session.shell.unwrap();
                    let matches = matches!(
                        (expect, shell),
                        (Expect::Volumes, Shell::Volumes)
                            | (Expect::Updates, Shell::Updates)
                            | (Expect::AntivirusUpdates, Shell::Antivirus)
                            | (Expect::AntivirusRealtime, Shell::Antivirus)
                            | (Expect::Autorun, Shell::Autorun)
                            | (Expect::ServicesReview, Shell::ServicesReview)
                            | (Expect::Messengers, Shell::Messengers)
                            | (Expect::AutoLogon, Shell::AutoLogon)
                    );
                    assert!(matches, "{} {:?}", session.label, step.items);
                }
                _ => assert!(session.shell.is_none(), "{}", session.label),
            }
        }
    }

    #[test]
    fn new_pc_screens_check_what_their_items_read() {
        let find = |item: &'static str| {
            steps()
                .find(|(_, step)| step.items.contains(&item))
                .unwrap_or_else(|| panic!("{item}"))
        };
        let (session, step) = find("PC-06");
        assert_eq!(session.label, "messengers");
        assert_eq!(session.program, "cmd.exe");
        assert_eq!(session.shell, Some(Shell::Messengers));
        assert!(!session.admin);
        assert_eq!(step.view, View::Console(Expect::Messengers));

        let (session, step) = find("PC-05");
        assert_eq!(session.label, "servicesReview");
        assert_eq!(session.shell, Some(Shell::ServicesReview));
        assert_eq!(step.view, View::Console(Expect::ServicesReview));

        let (session, step) = find("PC-12");
        assert_eq!(session.label, "autoLogon");
        assert_eq!(session.shell, Some(Shell::AutoLogon));
        assert!(!session.admin);
        assert!(!step.names);
        assert_eq!(step.view, View::Console(Expect::AutoLogon));

        let (session, step) = find("PC-07");
        assert_eq!(session.label, "fileSystems");
        assert!(session.admin);
        assert_eq!(session.program, "cmd.exe");
        assert_eq!(session.shell, Some(Shell::Volumes));
        assert_eq!(step.view, View::Console(Expect::Volumes));

        let (session, step) = find("PC-09");
        assert_eq!(session.label, "internetOptions");
        assert_eq!(
            session.arguments,
            ["shell32.dll,Control_RunDLL", "inetcpl.cpl"]
        );
        assert!(!session.admin);
        assert_eq!(
            step.view,
            View::Page {
                index: 6,
                of: 7,
                sign: Some(Sign::CheckBox(TEMPORARY_INTERNET_FILES)),
            }
        );

        let (session, step) = find("PC-10");
        assert_eq!(session.label, "updates");
        assert!(!session.admin);
        assert_eq!(session.program, "cmd.exe");
        assert_eq!(session.shell, Some(Shell::Updates));
        assert_eq!(step.view, View::Console(Expect::Updates));

        let (session, step) = find("PC-13");
        assert_eq!(session.label, "antivirus");
        assert!(!session.admin);
        assert_eq!(session.program, "cmd.exe");
        assert_eq!(session.shell, Some(Shell::Antivirus));
        assert_eq!(step.view, View::Console(Expect::AntivirusUpdates));

        let (session, step) = find("PC-14");
        assert_eq!(session.label, "antivirus");
        assert!(!session.admin);
        assert_eq!(session.program, "cmd.exe");
        assert_eq!(session.shell, Some(Shell::Antivirus));
        assert_eq!(step.view, View::Console(Expect::AntivirusRealtime));

        let (session, step) = find("PC-17");
        assert_eq!(session.label, "autorun");
        assert!(!session.admin);
        assert_eq!(session.program, "cmd.exe");
        assert_eq!(session.shell, Some(Shell::Autorun));
        assert_eq!(step.view, View::Console(Expect::Autorun));
    }

    #[test]
    fn windows_that_show_a_secret_are_never_opened() {
        for item in ["W-30", "W-31", "W-52"] {
            assert!(!covers(item), "{item}");
        }
        // PC-12 now has a console screen that prints no account name or password.
        assert!(covers("PC-12"));
    }

    #[test]
    fn windows_with_values_reports_hide_wait_for_the_original_values() {
        for item in [
            "W-03", "W-06", "W-11", "W-14", "W-16", "W-17", "W-27", "W-35", "W-37", "W-41", "W-49",
            "PC-04", "PC-11",
        ] {
            let step = steps().find(|(_, step)| step.items.contains(&item));
            assert!(step.is_some_and(|(_, step)| step.names), "{item}");
        }
        // The accounts services log on with are a column of theirs.
        for (session, step) in steps().filter(|(session, _)| session.label == "services") {
            let hidden = matches!(step.view, View::Place { hide: [4], .. });
            assert!(hidden, "{} {:?}", session.label, step.items);
        }
    }

    #[test]
    fn every_label_and_reason_has_a_text() {
        // The host registers these catalogs; here they are read as files.
        let catalogs = [
            include_str!("../../../../locales/ko-KR/audit.json"),
            include_str!("../../../../locales/en-US/audit.json"),
            include_str!("../../../../locales/es-ES/audit.json"),
            include_str!("../../../../locales/de-DE/audit.json"),
            include_str!("../../../../locales/ja-JP/audit.json"),
            include_str!("../../../../locales/fr-FR/audit.json"),
            include_str!("../../../../locales/ru-RU/audit.json"),
        ];
        for catalog in catalogs {
            let catalog: serde_json::Value = serde_json::from_str(catalog).unwrap();
            let has = |group: &str, key: &str| {
                let text = catalog["screen"][group][key].as_str();
                assert!(text.is_some_and(|text| !text.is_empty()), "{group}.{key}");
            };
            for session in SESSIONS {
                has("place", session.label);
            }
            for miss in [
                Miss::NeedsAdmin,
                Miss::NoDesktop,
                Miss::NoProgram,
                Miss::NoView,
                Miss::NoRow,
                Miss::NoContent,
                Miss::Blank,
                Miss::Names,
                Miss::Limit,
                Miss::Stopped,
            ] {
                has("miss", miss.code());
            }
        }
    }

    #[test]
    fn a_shared_window_goes_to_the_asked_items_only() {
        let session = &SESSIONS[0];
        let step = &session.steps[0];
        let picture = Picture {
            png: vec![1],
            names: true,
            partial: false,
        };
        let mut taken = Taken::default();
        taken.add(session, step, &["W-05", "W-09"], Ok(vec![picture]));
        taken.add(session, step, &["PC-01"], Err(Miss::NoView));
        let items: Vec<_> = taken.shots.iter().map(|shot| shot.item).collect();
        assert_eq!(items, ["W-05", "W-09"]);
        assert!(taken.shots.iter().all(|shot| shot.names));
        assert_eq!(taken.missed, [("PC-01", Miss::NoView)]);
    }

    const DOC: &str = include_str!("../../../../docs/development/kisa-evidence-screens.md");

    fn doc_rows(heading: &str) -> Vec<Vec<String>> {
        let mut inside = false;
        let mut table = false;
        let mut rows = Vec::new();
        for line in DOC.lines() {
            if line.starts_with("## ") {
                inside = line.trim() == heading;
                table = false;
                continue;
            }
            if !inside {
                continue;
            }
            let trimmed = line.trim();
            if !trimmed.starts_with('|') {
                if table {
                    break;
                }
                continue;
            }
            let cells: Vec<String> = trimmed
                .trim_matches('|')
                .split('|')
                .map(|cell| cell.trim().to_owned())
                .collect();
            if cells
                .iter()
                .all(|cell| cell.chars().all(|ch| ch == '-' || ch == ':'))
            {
                table = true;
                continue;
            }
            if table {
                rows.push(cells);
            }
        }
        rows
    }

    fn doc_items(heading: &str) -> HashSet<&'static str> {
        let mut items = HashSet::new();
        for row in doc_rows(heading) {
            if let Some(cell) = row.get(2) {
                for word in cell.split_whitespace() {
                    if let Some(item) = catalog::find(word) {
                        items.insert(item.id);
                    }
                }
            }
        }
        items
    }

    fn doc_count(name: &str) -> (usize, usize, usize) {
        let prefix = format!("| {name} |");
        let line = DOC
            .lines()
            .find(|line| line.starts_with(&prefix))
            .unwrap_or_else(|| panic!("{name}"));
        let values: Vec<usize> = line
            .trim_matches('|')
            .split('|')
            .skip(1)
            .map(|cell| cell.trim().parse().unwrap())
            .collect();
        (values[0], values[1], values[2])
    }

    #[test]
    fn the_document_lists_the_same_items_as_the_code() {
        let covered: HashSet<&'static str> = catalog::items(Profile::Server)
            .iter()
            .chain(catalog::items(Profile::Pc))
            .map(|item| item.id)
            .filter(|item| covers(item))
            .collect();
        let shown = doc_items("## 찍음");
        assert_eq!(shown, covered);
        let next = doc_items("## 다음 단계");
        let left = doc_items("## 찍지 않음");
        let mut all = HashSet::new();
        for (name, items) in [("찍음", &shown), ("다음 단계", &next), ("찍지 않음", &left)]
        {
            for item in items {
                assert!(
                    all.insert(*item),
                    "{item} in more than one section of {name}"
                );
            }
            let per = |profile: Profile| {
                catalog::items(profile)
                    .iter()
                    .filter(|item| items.contains(item.id))
                    .count()
            };
            let expected = (items.len(), per(Profile::Server), per(Profile::Pc));
            assert_eq!(doc_count(name), expected, "{name}");
        }
        assert_eq!(
            all.len(),
            catalog::items(Profile::Server).len() + catalog::items(Profile::Pc).len()
        );
        let admin: HashSet<&'static str> = steps()
            .filter(|(session, _)| session.admin)
            .flat_map(|(_, step)| step.items.iter().copied())
            .collect();
        assert!(
            DOC.contains(&format!("{}개 항목은 관리자 권한이 필요하다.", admin.len())),
            "{}",
            admin.len()
        );
    }
}
