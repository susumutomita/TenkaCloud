//! The problems that a shared service gets from this computer: what it can hold events with, what it
//! cannot run, and what goes away. The operator reads that before anything changes.

use std::collections::HashSet;
use std::path::Path;

use tenkacloud_battle::{coordination_catalog, keep_playable};
use tenkacloud_catalog::{CatalogLock, CatalogStore, Revision, Snapshot, problem_directories};
use tenkacloud_cloud::{Features, stack_offer};
use tenkacloud_core::clouds::{AMAZON, providers};
use tenkacloud_core::error::Result;
use tenkacloud_core::fail;
use tenkacloud_core::model::{LeftOut, Problem};
use tenkacloud_core::sources::{Offer, Origin};
use tenkacloud_docker::docker_catalog;
use tenkacloud_files::io_fault;
use tenkacloud_replica::{Remote, editions_in_use, record_offer, recorded_offer};
use tenkacloud_worker::Catalog;

use super::signin::{Action, again};
use super::terms::given;
use crate::assets;
use crate::catalogs::Catalogs;
use crate::clear::confirm;
use crate::options::Arguments;
use crate::output::say;

/// AWS Lambda unpacks no more than this, the executable included.
const UNPACKED: u64 = 250 << 20;
/// What an operator does before a service outside of AWS can enter accounts there.
const AWS_GUIDE: &str =
    "https://github.com/susumutomita/TenkaCloud/blob/main/DEPLOYMENT_GUIDE.md#aws-exercises";
/// How many names one line has before it only counts.
const NAMED: usize = 8;

/// What a service can enter to run problems there. Everywhere it has the rules of Battles.
#[derive(Clone, Copy)]
pub struct Reach {
    /// AWS accounts, as an identity of the operator, or a Simulator.
    pub amazon: bool,
    pub other_clouds: bool,
}

/// Which problems the operator wants.
#[derive(Clone, Copy)]
pub struct Asked<'a> {
    catalog: Option<&'a Path>,
    standard_only: bool,
}

/// What a service gets, and what the operator is told about it.
pub struct Selected {
    pub catalogs: Catalogs,
    pub catalog: Catalog,
    sources: Vec<Origin>,
    pub list: String,
}

/// A source as the operator of this computer knows it.
struct Place {
    /// With the whole path of a folder, for this terminal only.
    label: String,
    origin: Origin,
}

impl<'a> Asked<'a> {
    pub fn new(options: &'a Arguments) -> Result<Self> {
        let catalog = given(options, "catalog").map(Path::new);
        let standard_only = options.flag("standard-problems-only");
        if catalog.is_some() && standard_only {
            fail!("Name either --catalog or --standard-problems-only.");
        }
        Ok(Self {
            catalog,
            standard_only,
        })
    }

    /// Reads the problems as they are now. This changes nothing but this computer's own store.
    pub fn select(&self, home: &Path, own: assets::Catalog, reach: Reach) -> Result<Selected> {
        let mut named = self.catalog.map(Path::to_owned);
        if !self.standard_only {
            crate::pack::registered_for_a_service(home, own, &mut named)?;
        }
        let mut catalogs = Catalogs::select(home, own, named.as_deref())?;
        let standard = CatalogLock::parse(own.selection)?.sources;
        let places = catalogs.editions.iter();
        let places = places.map(|edition| place(edition, &standard));
        let mut places = places.collect::<Result<Vec<_>>>()?;
        for edition in &mut catalogs.editions {
            edition.revision = edition.revision.clone().without_place();
        }
        let catalog = offered(&catalogs.editions, reach)?;
        let list = listed(&places, &catalog);
        let ids = ids(&catalog);
        for place in &mut places {
            let problems = &mut place.origin.problem_ids;
            problems.retain(|id| ids.contains(id.as_str()));
        }
        Ok(Selected {
            catalogs,
            catalog,
            sources: places.into_iter().map(|place| place.origin).collect(),
            list,
        })
    }

    /// What brings a problem into this computer's part of a service, unless a catalog does.
    fn add(&self) -> Option<String> {
        let adds = self.catalog.is_none();
        adds.then(|| "tenkacloud pack add <folder>".into())
    }

    /// What deploys the service of these `options` again. Values that it needs again are for the
    /// operator to repeat, and not for a screen.
    fn deploy(&self, options: &Arguments) -> String {
        let mut deploy = again(options, Action::Deploy, "", false);
        for flag in ["require-identity", "other-clouds"] {
            if options.flag(flag) {
                deploy.push_str(&format!(" --{flag}"));
            }
        }
        let others = [
            "aws-account",
            "admin-domain",
            "access-team",
            "practice-battle",
        ];
        if others.iter().any(|name| given(options, name).is_some()) {
            deploy.push_str(" <the other options of the last time>");
        }
        if self.catalog.is_some() {
            deploy.push_str(" --catalog <your catalog>");
        }
        deploy
    }

    /// What a service says that has `selected` and that these `options` deploy.
    pub fn deployed(&self, selected: &Selected, options: &Arguments) -> Offer {
        Offer {
            deploy: Some(self.deploy(options)),
            ..self.started(selected)
        }
    }

    /// The same of one that starts on the computer with the problems, where nothing deploys it.
    pub fn started(&self, selected: &Selected) -> Offer {
        Offer {
            sources: selected.sources.clone(),
            add: self.add(),
            deploy: None,
        }
    }
}

fn place(edition: &Snapshot, standard: &[Revision]) -> Result<Place> {
    let directories = problem_directories(&edition.problem_root)?;
    let names = directories.iter().filter_map(|path| path.file_name());
    let (kind, label) = match &edition.revision {
        Revision::Git(git) => ("git", git.url.clone()),
        Revision::Local(local) => ("folder", local.path.clone()),
    };
    let known = edition.revision.digest();
    let kind = match standard.iter().any(|own| own.digest() == known) {
        true => "standard",
        false => kind,
    };
    let label = match kind {
        "standard" => kind.to_owned(),
        _ => label,
    };
    let location = match edition.revision.clone().without_place() {
        Revision::Git(git) => git.url,
        Revision::Local(local) => local.path,
    };
    Ok(Place {
        label,
        origin: Origin {
            kind: kind.into(),
            location,
            revision: edition.revision.commit().into(),
            problem_ids: names.map(|it| it.to_string_lossy().into_owned()).collect(),
        },
    })
}

/// The problems a service without containers of its own can offer.
fn offered(editions: &[Snapshot], reach: Reach) -> Result<Catalog> {
    let everything = Features {
        amazon: true,
        other_clouds: reach.other_clouds,
        ..Features::default()
    };
    let offer = stack_offer(editions, &everything)?;
    let (mut stacks, mut left_out) = (offer.problems, offer.left_out);
    if !reach.amazon {
        let without = without_amazon(&stacks)?;
        stacks.retain(|problem| without.iter().all(|it| it.problem_id != problem.problem_id));
        left_out.extend(without);
    }
    keep_playable(&mut stacks, &mut left_out);
    let (battles, not_offered) = coordination_catalog(editions)?;
    left_out.extend(not_offered);
    let exercises = docker_catalog(editions)?.into_iter();
    left_out.extend(exercises.map(|exercise| LeftOut {
        problem_id: exercise.problem_id,
        name: None,
        english_name: None,
        lacks: "docker".into(),
        reason: "it needs Docker, which this service does not run".into(),
    }));
    Ok(Catalog {
        battles,
        stacks,
        left_out,
    })
}

/// The problems that nobody lets the service deploy. Google Cloud trusts the same identity as AWS.
fn without_amazon(stacks: &[Problem]) -> Result<Vec<LeftOut>> {
    let mut without = Vec::new();
    for problem in stacks {
        let clouds = providers(&problem.definition)?;
        if clouds.iter().any(|it| matches!(&**it, AMAZON | "gcp")) {
            without.push(LeftOut {
                problem_id: problem.problem_id.clone(),
                name: None,
                english_name: None,
                lacks: "account".into(),
                reason: "it needs AWS, which this service may not enter without --aws-account and --aws-region".into(),
            });
        }
    }
    Ok(without)
}

fn ids(catalog: &Catalog) -> HashSet<&str> {
    let problems = catalog.battles.iter().chain(&catalog.stacks);
    problems.map(|problem| &*problem.problem_id).collect()
}

/// A table of two columns below a heading.
fn table(heading: &str, rows: &[(String, String)]) -> String {
    let width = rows.iter().map(|(name, _)| name.chars().count()).max();
    let width = width.unwrap_or_default();
    let rows = rows.iter();
    let rows = rows.map(|(name, text)| format!("\n  {name:width$}  {text}"));
    format!("{heading}{}", rows.collect::<String>())
}

fn named(ids: &[&str]) -> String {
    match ids.len() {
        0 => "none, see below".into(),
        all if all > NAMED => format!("{} and {} more", ids[..NAMED].join(", "), all - NAMED),
        _ => ids.join(", "),
    }
}

/// Why a service cannot run a problem, for a whole group of them.
fn because(lacks: &str) -> Option<&'static str> {
    match lacks {
        "account" => Some("AWS problems need --aws-account and --aws-region"),
        "clouds" => Some("problems in other clouds than AWS need --other-clouds"),
        "docker" => Some("Docker problems run on your own computer only"),
        _ => None,
    }
}

/// What the service gets from where, then what it cannot run and why. The operator's own problems
/// come one by one, as only their author can change them.
fn listed(places: &[Place], catalog: &Catalog) -> String {
    let offered = ids(catalog);
    let mut own = HashSet::new();
    let mut rows = Vec::new();
    for Place { label, origin } in places {
        let all = origin.problem_ids.iter().map(String::as_str);
        let here: Vec<&str> = all.clone().filter(|id| offered.contains(id)).collect();
        let text = if origin.kind == "standard" {
            format!("{} of {}: {}", here.len(), all.len(), named(&here))
        } else {
            own.extend(all);
            named(&here)
        };
        rows.push((label.clone(), text));
    }
    let mut lines = vec![table("The service will offer:", &rows)];
    let (mine, others): (Vec<&LeftOut>, Vec<_>) = catalog
        .left_out
        .iter()
        .partition(|entry| own.contains(&*entry.problem_id));
    if !mine.is_empty() {
        let reason = |it: &LeftOut| because(&it.lacks).map_or(it.reason.clone(), str::to_owned);
        let mine = mine.iter().map(|it| (it.problem_id.clone(), reason(it)));
        let mine: Vec<_> = mine.collect();
        lines.push(table("It cannot run these of yours:", &mine));
    }
    // The standard ones only as numbers. The service names them on its page of problems.
    let mut groups: Vec<(&str, usize)> = Vec::new();
    for entry in others {
        let Some(reason) = because(&entry.lacks) else {
            lines.push(entry.to_string());
            continue;
        };
        match groups.iter_mut().find(|(known, _)| *known == reason) {
            Some((_, count)) => *count += 1,
            None => groups.push((reason, 1)),
        }
    }
    if !groups.is_empty() {
        let groups = groups.iter();
        let groups = groups.map(|(reason, count)| (count.to_string(), (*reason).to_owned()));
        let groups: Vec<_> = groups.collect();
        lines.push(table("It cannot run these standard ones:", &groups));
    }
    if catalog.left_out.iter().any(|it| it.lacks == "account") {
        lines.push(format!("How to offer AWS problems: {AWS_GUIDE}"));
    }
    lines.join("\n")
}

/// What a deployment changes for those who create events.
pub enum Change {
    /// Nothing goes away, or nothing was there.
    None,
    /// An earlier version deployed the service, which did not say what it offers.
    Unknown,
    Fewer {
        /// With the source that each of them came from.
        gone: Vec<(String, String)>,
        /// The command of the last time, if it was another one.
        last: Option<String>,
    },
}

impl Change {
    fn between(before: Option<&Offer>, next: &Offer) -> Self {
        let Some(before) = before else {
            return Self::Unknown;
        };
        let gone = before.missing_from(next).into_iter();
        let gone = gone.map(|(id, source)| match &*source.kind {
            "standard" => (id, "a standard problem".into()),
            _ => (id, format!("from {}", source.location)),
        });
        let gone: Vec<_> = gone.collect();
        if gone.is_empty() {
            return Self::None;
        }
        let last = before.deploy.clone();
        let last = last.filter(|_| before.deploy != next.deploy);
        Self::Fewer { gone, last }
    }

    /// Compares with the service that runs on this database.
    pub async fn of(running: &dyn Remote, next: &Offer) -> Result<Self> {
        let before = match recorded_offer(running).await? {
            Some((_, body)) => Some(serde_json::from_str::<Offer>(&body)?),
            None => None,
        };
        Ok(Self::between(before.as_ref(), next))
    }

    fn describe(&self) -> Option<String> {
        match self {
            Self::None => None,
            Self::Unknown => Some(
                "An earlier version of TenkaCloud deployed this service, and did not write down its problems. Compare the list above with the Problems page of the service: what is not in the list goes away."
                    .into(),
            ),
            Self::Fewer { gone, last } => {
                let options = match last {
                    Some(last) => format!("The last time it was deployed with: {last}\n"),
                    None => String::new(),
                };
                Some(format!(
                    "{}\n{options}Events that exist keep them, no file is deleted, and you can add them again later. To keep offering them, answer N. Then add their folders on this computer with tenkacloud pack add <folder> and deploy again, or deploy from the computer that has them.",
                    table(
                        "WARNING: The service offers these problems now, and this deployment does not have them. New events can no longer use them:",
                        gone
                    )
                ))
            }
        }
    }

    /// Asks before anything changes in the cloud. Whoever agreed to a deployment in general did not
    /// agree to lose problems.
    pub fn agreed(&self, options: &Arguments) -> Result<bool> {
        if let Some(text) = self.describe() {
            say(text);
        }
        let fewer = matches!(self, Self::Fewer { .. }) && !options.flag("allow-fewer-problems");
        match (options.flag("yes"), fewer) {
            (true, false) => Ok(true),
            (true, true) => fail!(
                "Nothing was changed. --yes alone does not take problems away. Add --allow-fewer-problems if new events shall go on without them."
            ),
            (false, true) => {
                confirm("Nothing has changed yet. Go on without these problems? [y/N] ")
            }
            (false, false) => confirm("Nothing has changed yet. Go on? [y/N] "),
        }
    }
}

/// Has the service say what it offers, and the next deployment compare with it.
pub async fn write_down(remote: &dyn Remote, offer: &Offer) -> Result<()> {
    record_offer(remote, &serde_json::to_string(offer)?).await
}

/// Whether events that are not over keep all that they show when a service has these `editions` of
/// the problems, or else the operator goes on without that.
pub async fn keeps_events(
    remote: &dyn Remote,
    editions: &[String],
    options: &Arguments,
) -> Result<bool> {
    let in_use = editions_in_use(remote).await?;
    if in_use.iter().all(|digest| editions.contains(digest)) {
        return Ok(true);
    }
    say(
        "Events that are not over use an earlier edition of the problems, which only the machine has that deployed it. Deployed from here, their diagrams and controls go missing. Deploy from that machine, or end those events first.",
    );
    Ok(options.flag("yes") || confirm("Go on without them? [y/N] ")?)
}

fn size(path: &Path) -> Result<u64> {
    let failed = |error| io_fault(path, &error);
    let about = std::fs::symlink_metadata(path).map_err(failed)?;
    if !about.is_dir() {
        return Ok(about.len());
    }
    let mut sum = 0;
    for entry in std::fs::read_dir(path).map_err(failed)? {
        sum += size(&entry.map_err(failed)?.path())?;
    }
    Ok(sum)
}

/// Fails if AWS Lambda would not take the executable with these editions.
pub fn fit(executable: usize, store: &CatalogStore, editions: &[Revision]) -> Result<()> {
    let mut all = executable as u64;
    let mut problems = Vec::new();
    for edition in editions {
        let directory = store.snapshot_directory(edition.digest());
        all += size(&directory)?;
        for problem in problem_directories(&directory.join(edition.problems_root()))? {
            let name = problem.file_name().unwrap_or_default();
            problems.push((name.to_string_lossy().into_owned(), size(&problem)?));
        }
    }
    match too_large(all, problems) {
        Some(reason) => fail!("{reason}"),
        None => Ok(()),
    }
}

fn too_large(all: u64, mut problems: Vec<(String, u64)>) -> Option<String> {
    if all <= UNPACKED {
        return None;
    }
    let megabytes = |bytes: u64| format!("{} MB", bytes.div_ceil(1 << 20));
    problems.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    problems.truncate(NAMED);
    let problems = problems.into_iter();
    let problems: Vec<_> = problems
        .map(|(name, size)| (name, megabytes(size)))
        .collect();
    let heading = format!(
        "AWS Lambda takes {} for the executable and its problems together, and these are {}. Nothing was changed in the account. Make the files of the largest problems smaller, or deploy without your own problems with --standard-problems-only:",
        megabytes(UNPACKED),
        megabytes(all)
    );
    Some(table(&heading, &problems))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use serde_json::{Value, json};
    use tenkacloud_catalog::{Selection, create_pack};
    use tenkacloud_core::error::Fault;

    use super::*;

    const NAMES: [&str; 6] = ["to", "name", "region", "catalog", "aws-account", "mail"];
    const MARKS: [&str; 5] = [
        "yes",
        "standard-problems-only",
        "allow-fewer-problems",
        "require-identity",
        "other-clouds",
    ];

    fn options(arguments: &[&str]) -> Result<Arguments> {
        let arguments = arguments.iter().map(|it| (*it).to_owned());
        Arguments::parse(&arguments.collect::<Vec<_>>(), &NAMES, &MARKS)
    }

    /// A computer with one standard problem and these folders with problems of its own.
    struct Computer {
        home: tempfile::TempDir,
        own: assets::Catalog,
    }

    impl Computer {
        fn new() -> Result<Self> {
            let home = tempfile::tempdir().map_err(|_| Fault::internal("directory"))?;
            let standard = home.path().join("standard");
            create_pack(&standard, "aws/cloudformation")?;
            let problems = standard.join("problems/challenges");
            let file = problems.join("usual/metadata.json");
            let failed = |error| io_fault(&file, &error);
            fs::rename(problems.join("first-secret"), problems.join("usual")).map_err(failed)?;
            let about = fs::read_to_string(&file).map_err(failed)?;
            fs::write(&file, about.replace("\"first-secret\"", "\"usual\"")).map_err(failed)?;
            let store = CatalogStore::at(&home.path().join("origin/catalog-store"))?;
            store.download(&Selection::directory(&standard)?)?;
            let own = assets::Catalog {
                selection: store.selection_text()?.leak(),
                archive: store.build_archive()?.leak(),
            };
            Ok(Self { home, own })
        }

        fn register(&self, folders: &[(&str, &str)]) -> Result<()> {
            let mut sources = Vec::new();
            for (name, runtime) in folders {
                let folder = self.home.path().join(name);
                if !folder.exists() {
                    create_pack(&folder, runtime)?;
                }
                sources.push(json!({ "path": folder }));
            }
            let file = self.home.path().join("added-problems.json");
            let failed = |error| io_fault(&file, &error);
            let registry = json!({ "schemaVersion": 1, "sources": sources });
            fs::write(&file, registry.to_string()).map_err(failed)?;
            fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).map_err(failed)
        }

        fn select(&self, arguments: &[&str]) -> Result<Selected> {
            self.reaching(arguments, true)
        }

        fn reaching(&self, arguments: &[&str], amazon: bool) -> Result<Selected> {
            let reach = Reach {
                amazon,
                other_clouds: false,
            };
            Asked::new(&options(arguments)?)?.select(self.home.path(), self.own, reach)
        }
    }

    fn offered_by(selected: &Selected) -> Vec<(&str, &str, &[String])> {
        let sources = selected.sources.iter();
        let told = sources.map(|it| (&*it.kind, &*it.location, &*it.problem_ids));
        told.collect()
    }

    #[test]
    fn a_service_gets_the_problems_that_were_added_on_this_computer() -> Result<()> {
        let computer = Computer::new()?;
        let usual = ["usual".to_owned()];
        let alone = computer.select(&[])?;
        assert_eq!(offered_by(&alone), [("standard", "standard", &usual[..])]);
        assert!(!alone.list.contains("yours"), "{}", alone.list);

        computer.register(&[("mine", "aws/cloudformation"), ("shop", "docker/compose")])?;
        let all = computer.select(&[])?;
        let first = ["first-secret".to_owned()];
        assert_eq!(
            offered_by(&all),
            [
                ("standard", "standard", &usual[..]),
                ("folder", "mine", &first[..]),
                ("folder", "shop", &[][..]),
            ]
        );
        let home = computer.home.path().display().to_string();
        let lines: Vec<&str> = all.list.lines().collect();
        assert_eq!(lines[0], "The service will offer:");
        assert!(lines[1].starts_with("  standard "), "{}", all.list);
        assert!(lines[1].ends_with("  1 of 1: usual"), "{}", all.list);
        assert_eq!(lines[2], format!("  {home}/mine  first-secret"));
        assert_eq!(lines[3], format!("  {home}/shop  none, see below"));
        assert_eq!(
            lines[4..],
            [
                "It cannot run these of yours:",
                "  free-coffee  Docker problems run on your own computer only",
            ]
        );
        // Where the folders are stays on this computer.
        let sent = [
            serde_json::to_string(&Asked::new(&options(&[])?)?.started(&all))?,
            serde_json::to_string(&all.catalog)?,
        ];
        assert!(!sent.concat().contains(&format!("{home}/mine")));

        // The next deployment from here has them again, as they are then.
        let digest = |selected: &Selected| selected.sources[1].revision.clone();
        let file = computer
            .home
            .path()
            .join("mine/problems/challenges/first-secret/template.yaml");
        let failed = |error| io_fault(&file, &error);
        let template = fs::read_to_string(&file).map_err(failed)?;
        fs::write(&file, format!("{template}\n# better\n")).map_err(failed)?;
        let next = computer.select(&[])?;
        assert_ne!(digest(&next), digest(&all));
        // Events that were created in between keep the files of their edition.
        let kept = next.catalogs.digests();
        let before = all.catalogs.editions.iter();
        assert!(
            before
                .map(|it| it.revision.digest())
                .all(|it| kept.iter().any(|one| one == it))
        );

        let standard = computer.select(&["--standard-problems-only"])?;
        assert_eq!(
            offered_by(&standard),
            [("standard", "standard", &usual[..])]
        );
        let shop = computer.home.path().join("shop").display().to_string();
        let named = computer.select(&["--catalog", &shop])?;
        assert_eq!(offered_by(&named), [("folder", "shop", &[][..])]);
        assert!(
            computer
                .select(&["--catalog", &shop, "--standard-problems-only"])
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn a_service_without_an_aws_account_says_that_it_cannot_run_aws_problems() -> Result<()> {
        let computer = Computer::new()?;
        computer.register(&[("mine", "aws/cloudformation")])?;
        let selected = computer.reaching(&[], false)?;
        assert!(selected.catalog.stacks.is_empty());
        let none: [&str; 0] = [];
        for (_, _, offered) in offered_by(&selected) {
            assert_eq!(offered, none);
        }
        // Organizers read on the screen what the operator reads here.
        let left_out = selected.catalog.left_out.iter();
        let left_out: Vec<_> = left_out.map(|it| (&*it.problem_id, &*it.lacks)).collect();
        assert_eq!(
            left_out,
            [("usual", "account"), ("first-secret", "account")]
        );
        for expected in [
            "  first-secret  AWS problems need --aws-account and --aws-region",
            "  1  AWS problems need --aws-account",
            AWS_GUIDE,
        ] {
            assert!(selected.list.contains(expected), "{}", selected.list);
        }
        Ok(())
    }

    #[test]
    fn a_broken_problem_of_ones_own_stops_the_deployment() -> Result<()> {
        let computer = Computer::new()?;
        computer.register(&[("mine", "aws/cloudformation")])?;
        let file = computer
            .home
            .path()
            .join("mine/problems/challenges/first-secret/metadata.json");
        fs::write(&file, "{}").map_err(|error| io_fault(&file, &error))?;
        let refused = computer.select(&[]).err().map(|error| error.to_string());
        let refused = refused.unwrap_or_default();
        assert!(refused.contains("nothing was deployed"), "{refused}");
        assert!(refused.contains("first-secret/metadata.json"), "{refused}");
        assert!(computer.select(&["--standard-problems-only"]).is_ok());
        Ok(())
    }

    fn offer(sources: &[&[&str]]) -> Offer {
        let source = |ids: &&[&str]| Origin {
            kind: "folder".into(),
            location: "mine".into(),
            revision: "1".into(),
            problem_ids: ids.iter().map(|id| (*id).to_owned()).collect(),
        };
        Offer {
            sources: sources.iter().map(source).collect(),
            ..Offer::default()
        }
    }

    #[test]
    fn problems_only_go_away_when_somebody_says_so() -> Result<()> {
        let now = offer(&[&["a", "b"], &["c"]]);
        // It does not matter where a problem comes from.
        let same = Change::between(Some(&now), &offer(&[&["c", "a", "b", "d"]]));
        assert!(matches!(same, Change::None) && same.agreed(&options(&["--yes"])?)?);
        let fewer = Change::between(Some(&now), &offer(&[&["b"]]));
        let text = fewer.describe().unwrap_or_default();
        assert!(
            text.contains("\n  a  from mine\n  c  from mine\n"),
            "{text}"
        );
        let refused = fewer.agreed(&options(&["--yes"])?).unwrap_err().to_string();
        assert!(refused.contains("--allow-fewer-problems"), "{refused}");
        assert!(fewer.agreed(&options(&["--yes", "--allow-fewer-problems"])?)?);
        // An option that is missing this time is the likely reason.
        let mut before = offer(&[&["a", "b"]]);
        before.deploy = Some("tenkacloud deploy aws --other-clouds".into());
        let fewer = Change::between(Some(&before), &offer(&[&["b"]]));
        let text = fewer.describe().unwrap_or_default();
        assert!(
            text.contains("with: tenkacloud deploy aws --other-clouds\n"),
            "{text}"
        );
        // Nobody can compare with a service that says nothing. The operator is told.
        let unknown = Change::between(None, &now);
        assert!(unknown.describe().is_some() && unknown.agreed(&options(&["--yes"])?)?);
        Ok(())
    }

    #[test]
    fn the_largest_problems_are_named_when_aws_takes_no_more() {
        let problems = |sizes: &[(&str, u64)]| {
            let sizes = sizes.iter();
            sizes
                .map(|(name, size)| ((*name).to_owned(), *size))
                .collect()
        };
        assert_eq!(too_large(UNPACKED, problems(&[("a", 1)])), None);
        let all = [("small", 1 << 20), ("film", 200 << 20), ("maps", 50 << 20)];
        let told = too_large(300 << 20, problems(&all)).unwrap_or_default();
        assert!(
            told.contains("takes 250 MB") && told.contains("these are 300 MB"),
            "{told}"
        );
        assert!(
            told.ends_with("\n  film   200 MB\n  maps   50 MB\n  small  1 MB"),
            "{told}"
        );
    }

    #[test]
    fn the_service_shows_the_command_that_deployed_it() -> Result<()> {
        let of = |arguments: &[&str]| -> Result<(Option<String>, String)> {
            let options = options(arguments)?;
            let asked = Asked::new(&options)?;
            Ok((asked.add(), asked.deploy(&options)))
        };
        let add = || Some("tenkacloud pack add <folder>".to_owned());
        assert_eq!(
            of(&["--to=aws", "--name=main", "--yes", "--mail=me@example.com"])?,
            (add(), "tenkacloud deploy aws".into())
        );
        let play = [
            "--to=aws",
            "--name=play",
            "--region=eu-west-1",
            "--require-identity",
        ];
        assert_eq!(
            of(&play)?.1,
            "tenkacloud deploy aws --name play --region eu-west-1 --require-identity"
        );
        assert_eq!(
            of(&[
                "--to=cloudflare",
                "--name=main",
                "--aws-account=999999999999"
            ])?
            .1,
            "tenkacloud deploy cloudflare <the other options of the last time>"
        );
        // Problems of this computer do not join a catalog that the operator names.
        assert_eq!(
            of(&["--to=cloudflare", "--catalog=/home/me/all.json"])?,
            (
                None,
                "tenkacloud deploy cloudflare --catalog <your catalog>".into()
            )
        );
        Ok(())
    }

    #[test]
    fn what_a_deployment_writes_down_is_what_the_next_one_and_the_service_read() -> Result<()> {
        let offer = offer(&[&["a"]]);
        let written: Value = serde_json::to_value(&offer)?;
        assert_eq!(written["sources"][0]["problemIds"], json!(["a"]));
        assert_eq!(serde_json::from_value::<Offer>(written)?, offer);
        Ok(())
    }
}
