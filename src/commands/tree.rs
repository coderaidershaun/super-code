//! Provides writer worktrees and merges, to support parallel work so that each worker can edit
//! in its own folder.

use std::fs;
use std::path::{Path, PathBuf};

use super::packets::{JobPlace, artefacts};
use super::stdout::print_to_stdout;
use super::store_options::StoreOptions;
use crate::error::Error;
use crate::halt;
use crate::packets::git::{self, GitError, Merged};
use crate::store::{PacketRecord, Store};

/// Give a parallel writer its own worktree, and merge its work back into the orchestrator's.
#[derive(clap::Args)]
#[command(after_help = "\
The packet is the folder in SUPER_CODE_PACKET, which `super-code packets start` sets for each
orchestrator, or --packet DIR.

`tree new` makes a worktree from a snapshot of the orchestrator's worktree, on its own branch,
and prints its path; start the writer with `super-code run --cwd <path>`. `tree merge <path>`
commits the writer's work, commits the orchestrator's, and merges the writer's branch into it.
On a conflict it leaves the conflict markers, prints the files and exits 1.")]
pub struct TreeOptions {
    #[command(subcommand)]
    action: Action,

    /// The packet folder [default: SUPER_CODE_PACKET]
    #[arg(long, value_name = "DIR", env = "SUPER_CODE_PACKET")]
    packet: Option<PathBuf>,

    #[command(flatten)]
    store: StoreOptions,
}

#[derive(clap::Subcommand)]
enum Action {
    /// Make a worktree for one more writer, and print its path
    New {
        /// A few words for the branch's commit
        #[arg(long)]
        label: Option<String>,
    },
    /// Merge a writer's worktree into the orchestrator's
    Merge {
        /// The worktree `tree new` printed
        path: PathBuf,
    },
}

fn refused(reason: String) -> Error {
    Error::CheckRefused { reason }
}

/// The packet, its worktree, and the store, or why there are none.
fn packet_of(cwd: &Path, options: &TreeOptions) -> Result<(Store, PacketRecord, PathBuf), Error> {
    let given = options.packet.clone().ok_or(Error::NoPacket)?;
    let store = options.store.open(cwd)?;
    halt::refuse_if_open(&store)?;
    let dir = fs::canonicalize(&given).unwrap_or_else(|_| given.clone());
    let Some(packet) = store.packet_by_dir(&dir.display().to_string())? else {
        return Err(Error::PacketUnknown { dir: given });
    };
    if packet.status != "running" {
        return Err(refused(format!(
            "packet {} is {}; it starts nothing more",
            packet.id, packet.status
        )));
    }
    let Some(tree) = packet.tree.clone().map(PathBuf::from) else {
        return Err(refused(format!("packet {} has no worktree", packet.id)));
    };
    Ok((store, packet, tree))
}

/// # Errors
/// [`Error::CheckRefused`], the halt `worktree-failed`, and the errors of the
/// store and of stdout.
pub fn run(cwd: &Path, options: &TreeOptions) -> Result<(), Error> {
    let (store, packet, tree) = packet_of(cwd, options)?;
    let _lock = packet.lock_current(&store)?;
    let failed = |error: GitError| halt::raise(&store, "worktree-failed", &error.to_string());
    let project =
        crate::packets::project_of_packet(Path::new(&packet.dir)).ok_or(Error::NoPacket)?;
    let place = JobPlace::of(&project, &packet.job)?;
    let top = git::top(&project).map_err(failed)?;
    let root = git::top(&tree).map_err(failed)?;
    artefacts::require(&place, &top, &root, &packet.id)?;
    match &options.action {
        Action::New { label } => {
            super::run::writers_idle(&store, &packet, &[&root])?;
            let folder = git::trees_root(&top).join(&packet.job);
            // Making the folder is what takes the name: two writers asked for
            // at once each get their own, where a count of the folders there
            // would give both the same one.
            fs::create_dir_all(&folder).map_err(|source| Error::Io {
                path: folder.clone(),
                source,
            })?;
            let mut number = 1;
            let (name, path) = loop {
                let name = format!("{}-w{number}", packet.id);
                let path = folder.join(&name);
                match fs::create_dir(&path) {
                    Ok(()) => break (name, path),
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => number += 1,
                    Err(source) => return Err(Error::Io { path, source }),
                }
            };
            let message = format!(
                "super-code: the start of {name}{}",
                label
                    .as_deref()
                    .map(|label| format!(", {label}"))
                    .unwrap_or_default()
            );
            let start = git::snapshot(&tree, &message).map_err(failed)?;
            artefacts::open(&place, &store, &top, &path, &name, &start)?;
            print_to_stdout(&format!("{}\n", path.display()))
        }
        Action::Merge { path } => {
            let path = fs::canonicalize(path).map_err(|source| Error::Io {
                path: path.clone(),
                source,
            })?;
            let branch = git::git(&path, &["rev-parse", "--abbrev-ref", "HEAD"]).map_err(failed)?;
            let ours = format!("super-code/{}/{}-w", packet.job, packet.id);
            if !branch.strip_prefix(&ours).is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit())
            }) {
                return Err(refused(format!(
                    "{} is not a worktree of packet {}",
                    path.display(),
                    packet.id
                )));
            }
            let name = branch.rsplit('/').next().ok_or(Error::NoPacket)?;
            artefacts::require(&place, &top, &path, name)?;
            super::run::writers_idle(&store, &packet, &[&root, &path])?;
            let never = crate::config::orchestration::never_of(&project);
            let message = format!("super-code: the work of {branch}");
            git::commit_all(&path, &message, &never).map_err(failed)?;
            let message = "super-code: the orchestrator's work before a merge";
            git::commit_all(&tree, message, &never).map_err(failed)?;
            match git::merge(&tree, &branch, &format!("super-code: merge {branch}"))
                .map_err(failed)?
            {
                Merged::Clean => {
                    artefacts::included(&place, &store, &top, &path, name)?;
                    print_to_stdout(&format!("merged {branch}\n"))
                }
                Merged::Conflict(files) => {
                    print_to_stdout(&(files.join("\n") + "\n"))?;
                    Err(refused(format!(
                        "the merge of {branch} has conflicts in the files above; resolve them in {}, then commit",
                        tree.display()
                    )))
                }
            }
        }
    }
}
