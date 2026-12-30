//! Spec: docs/spec/store.md
//!
//! The generations: their manifests, the objects they name, and where their
//! destinations and external links stand.

use super::{Checkup, Dangles, Dangling, Finding, Left, Opened, optional};
use crate::deploy::generation::Generation;
use crate::deploy::{self, DeployError, Phase, stage};
use crate::port::{FsRead, Name, ObjectKind};
use crate::workspace;
use std::collections::BTreeMap;
use std::io;
use std::path::Path;

/// What a metadata lookup of `path` finds, every link followed: `None` when
/// something is there. Nothing is opened for reading, listed or run: only
/// the directories on the way are entered and the links read.
pub fn lookup<F: FsRead>(fs: &F, path: &Path) -> Option<Dangles> {
    let mut path = path.to_path_buf();
    for _ in 0..=40 {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            // `/` itself.
            return None;
        };
        let found = workspace::reach(fs, parent).and_then(|mut reached| {
            let spelled = reached.path();
            let dir = reached
                .dirs
                .pop()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            let name = Name::new(name)?;
            let meta = fs.metadata(&dir, &name)?;
            match meta.kind {
                ObjectKind::Symlink => Ok(Some(spelled.join(fs.read_link(&dir, &name)?))),
                ObjectKind::Dir | ObjectKind::File | ObjectKind::Other => Ok(None),
            }
        });
        match found {
            Ok(None) => return None,
            Ok(Some(next)) => path = next,
            Err(error) => {
                return Some(match error.kind() {
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Dangles::Absent,
                    io::ErrorKind::InvalidInput if error.to_string().contains("too many links") => {
                        Dangles::Loop
                    }
                    _ => Dangles::Unverifiable(error.to_string()),
                });
            }
        }
    }
    Some(Dangles::Loop)
}

/// The generations, the objects they name, and the temporaries beside the
/// destinations of the one `current` names and the one being left.
pub(super) fn generations<F: FsRead>(
    fs: &F,
    opened: &Opened<F::Dir>,
    home: &Path,
    checkup: &mut Checkup,
) -> Result<Vec<(u64, Generation)>, DeployError> {
    let mut read = Vec::new();
    let Some(dir) = optional(fs, &opened.dir, "generations")? else {
        return Ok(read);
    };
    let visited = match deploy::phase(fs, &opened.dir)? {
        Phase::Settled { current } => {
            checkup.current_generation = current;
            vec![current]
        }
        Phase::Converging { from, to } => {
            checkup.current_generation = Some(to);
            vec![Some(to), Some(from)]
        }
    };
    for number in deploy::commit::numbers(fs, &dir)? {
        checkup.generations = checkup.generations.saturating_add(1);
        checkup.generation_numbers.push(number);
        let generation = match deploy::read_generation(fs, &dir, number) {
            Ok(generation) => generation,
            Err(error) => {
                let missing = error
                    .io()
                    .is_some_and(|error| error.kind() == io::ErrorKind::NotFound);
                checkup.findings.push(Finding::Manifest {
                    generation: number,
                    why: if missing {
                        "it is missing".into()
                    } else {
                        error.to_string()
                    },
                });
                continue;
            }
        };
        if let Some(finding) = missing(fs, &opened.path, number, &generation)? {
            checkup.findings.push(finding);
        }
        if visited.contains(&Some(number)) {
            beside(fs, &opened.path, home, &generation, &mut checkup.left)?;
        }
        if visited.first() == Some(&Some(number)) {
            for slot in &generation.slots {
                let Some(target) = &slot.external_target else {
                    continue;
                };
                if let Some(why) = lookup(fs, Path::new(target)) {
                    checkup.dangling.push(Dangling {
                        destination: slot.destination.clone(),
                        target: target.clone(),
                        why,
                    });
                }
            }
        }
        read.push((number, generation));
    }
    Ok(read)
}

pub(super) fn missing<F: FsRead>(
    fs: &F,
    state: &Path,
    number: u64,
    generation: &Generation,
) -> io::Result<Option<Finding>> {
    let Some(object) = stage::missing(fs, state, generation)? else {
        return Ok(None);
    };
    for slot in generation.slots.iter().filter(|slot| slot.object == object) {
        if let Some(path) = slot.source.as_deref().map(Path::new)
            && path.is_absolute()
            && !path.starts_with(state)
            && !stage::there(fs, path)?
        {
            return Ok(Some(Finding::MissingSource {
                generation: number,
                path: path.to_owned(),
            }));
        }
    }
    Ok(Some(Finding::Missing {
        generation: number,
        object,
    }))
}

/// A temporary that stands beside a destination of `generation`.
fn beside<F: FsRead>(
    fs: &F,
    state: &Path,
    home: &Path,
    generation: &Generation,
    left: &mut Vec<Left>,
) -> io::Result<()> {
    let mut seen = BTreeMap::new();
    deploy::retained::beside(fs, home, state, generation, &mut seen)?;
    for (path, destination) in seen {
        if !left
            .iter()
            .any(|entry| matches!(entry, Left::Beside {path: p, ..} if *p == path))
        {
            left.push(Left::Beside { destination, path });
        }
    }
    Ok(())
}
