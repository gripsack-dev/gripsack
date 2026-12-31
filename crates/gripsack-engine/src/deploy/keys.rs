//! Spec: docs/spec/patch.md
//!
//! Some keys of a file whose other keys are a program's: what a switch finds
//! in the document and what it makes of it. The kernel decides each key
//! ([`patch`]); this module gives it a cell for each owned key and one for
//! everything else, and holds the new text against its answer.
//!
//! The keys that go are undone first and the keys that come are written into
//! the result, so a key may take the place of one above or below it.

use super::generation::{Key, KeyFormat, Keys, Slot, digest, sha};
use crate::store::Sha256;
use gripsack_kernel::Digest;
use gripsack_kernel::deploy::Live;
use gripsack_kernel::patch::{self, Cell};
use gripsack_manifest::document::{self, Change, Fault, Format, KeyPath, Tree};

/// The entries whose keys a document is read for. Both are of `patch`, or
/// one is there alone.
#[derive(Debug, Clone, Copy)]
pub struct View<'s> {
    /// What Gripsack has in the document, with what each key had before.
    pub from: Option<&'s Slot>,
    /// What the destination is to be.
    pub to: Option<&'s Slot>,
}

impl<'s> View<'s> {
    /// The entry of a destination that stays or comes.
    pub fn entering(from: Option<&'s Slot>, to: &'s Slot) -> Self {
        Self { from, to: Some(to) }
    }

    /// The entry of a destination that goes.
    pub fn leaving(from: &'s Slot) -> Self {
        Self {
            from: Some(from),
            to: None,
        }
    }

    /// The entry that decides how the destination is observed: `to`'s, or
    /// `from`'s when the path leaves (#481, note 3).
    pub fn slot(self) -> Option<&'s Slot> {
        self.to.or(self.from)
    }
}

/// A key and its value.
pub type Held = (KeyPath, String);

/// A document as a switch finds it.
#[derive(Debug, Clone)]
pub struct Reading {
    /// How converge observes the destination.
    pub live: Live,
    /// Those of them Gripsack does not have yet, for the ledger.
    pub coming: Vec<Key>,
    /// The keys of `to`, each with what it had before Gripsack.
    pub keys: Vec<Key>,
    /// What neither generation wrote at a key of `to`, and whether Gripsack
    /// has the key already.
    pub theirs: Vec<(Held, bool)>,
    /// What a key that goes had before, where someone changed it since.
    pub forsaken: Vec<Held>,
    /// The document after the switch.
    pub text: String,
}

fn valued(value: &str) -> Digest {
    digest(&Sha256::of(format!("gripsack-key\0{value}").as_bytes()))
}

/// The object of a set of keys: no live file and no object equals it.
fn object(kind: &str, keys: &[Held]) -> Sha256 {
    let mut bytes = format!("gripsack-keys\0{kind}\0").into_bytes();
    bytes.extend(serde_json::to_vec(keys).unwrap_or_default());
    Sha256::of(&bytes)
}

impl KeyFormat {
    pub fn document(self) -> Format {
        match self {
            KeyFormat::Json => Format::Json,
            KeyFormat::Toml => Format::Toml,
            KeyFormat::Ini => Format::Ini,
        }
    }

    pub fn of(format: Format) -> Self {
        match format {
            Format::Json => KeyFormat::Json,
            Format::Toml => KeyFormat::Toml,
            Format::Ini => KeyFormat::Ini,
        }
    }
}

impl Keys {
    /// The keys of a patch, ascending, with nothing known of what they had.
    pub fn new(format: Format, keys: Vec<Held>) -> Self {
        let mut values: Vec<Key> = keys
            .into_iter()
            .map(|(path, value)| Key {
                path,
                value,
                displaced: None,
            })
            .collect();
        values.sort_by(|a, b| a.path.cmp(&b.path));
        Self {
            format: KeyFormat::of(format),
            values,
        }
    }

    /// What the entry's object is.
    pub fn object(&self) -> Sha256 {
        let keys: Vec<Held> = self
            .values
            .iter()
            .map(|key| (key.path.clone(), key.value.clone()))
            .collect();
        object(self.format.document().word(), &keys)
    }

    pub fn key(&self, path: &[String]) -> Option<&Key> {
        self.values.iter().find(|key| key.path == path)
    }
}

/// The value at `path`; one above it that holds no keys stands for it.
fn standing(tree: &Tree, format: Format, path: &[String]) -> Option<String> {
    let found = match tree.get(path) {
        Ok(found) => found,
        Err(Fault::NotATable(above)) => tree.get(&above).ok().flatten(),
        Err(Fault::Syntax(_) | Fault::NoPlace(_)) => None,
    };
    found.map(|found| found.literal(format))
}

/// Everything in the document but these keys, as one value.
fn rest<'k>(tree: &Tree, format: Format, keys: impl Iterator<Item = &'k KeyPath>) -> Digest {
    let mut tree = tree.clone();
    for path in keys {
        tree.remove(path);
    }
    valued(&tree.pruned().literal(format))
}

/// One key of a document in one step of the switch.
struct Step {
    path: KeyPath,
    live: Option<String>,
    from: Option<String>,
    to: Option<String>,
    origin: Option<String>,
}

impl Step {
    fn cell(&self) -> Cell {
        let valued = |value: &Option<String>| value.as_deref().map(valued);
        Cell {
            live: valued(&self.live),
            from: valued(&self.from),
            to: valued(&self.to),
            origin: valued(&self.origin),
        }
    }

    /// The text of the value the kernel wants here.
    fn named(&self, wanted: Option<&Digest>) -> Option<String> {
        let wanted = wanted?;
        [&self.to, &self.origin, &self.live]
            .into_iter()
            .flatten()
            .find(|value| valued(value).same(wanted))
            .cloned()
    }
}

/// `text` as the kernel's answer for `steps` has it, and the cells it
/// answered for.
///
/// # Errors
///
/// `NoPlace` when the new text would not say exactly that.
fn stepped(format: Format, text: &str, steps: &[Step]) -> Result<(String, Vec<Cell>), Fault> {
    let tree = document::read(format, text)?;
    let others = |tree: &Tree| rest(tree, format, steps.iter().map(|step| &step.path));
    let mut cells: Vec<Cell> = steps.iter().map(Step::cell).collect();
    cells.push(Cell {
        live: Some(others(&tree)),
        from: None,
        to: None,
        origin: None,
    });
    let wanted = patch::patched(&cells);
    let mut changes = Vec::new();
    for (step, wanted) in steps.iter().zip(&wanted) {
        let value = step.named(wanted.as_ref());
        if value != step.live {
            changes.push(Change {
                path: step.path.clone(),
                value,
            });
        }
    }
    let next = document::edited(format, text, &changes)?;
    let tree = document::read(format, &next)?;
    let mut found: Vec<Option<Digest>> = steps
        .iter()
        .map(|step| standing(&tree, format, &step.path).as_deref().map(valued))
        .collect();
    found.push(Some(others(&tree)));
    let same = |a: &Option<Digest>, b: &Option<Digest>| match (a, b) {
        (Some(a), Some(b)) => a.same(b),
        (None, None) => true,
        (Some(_), None) | (None, Some(_)) => false,
    };
    if found.len() == wanted.len() && found.iter().zip(&wanted).all(|(a, b)| same(a, b)) {
        return Ok((next, cells));
    }
    let path = changes.into_iter().next().map(|change| change.path);
    Err(Fault::NoPlace(path.unwrap_or_default()))
}

/// What the switch of `view` finds in a document and makes of it; `None` is
/// a file that is not there, an empty document.
///
/// # Errors
///
/// `Syntax` for bytes that are no document of the format; `NotATable` and
/// `NoPlace` for one where a key cannot be.
pub fn reading(bytes: Option<&[u8]>, view: View<'_>) -> Result<Reading, Fault> {
    let from = view.from.and_then(|slot| slot.keys.as_ref());
    let to = view.to.and_then(|slot| slot.keys.as_ref());
    let format = to
        .or(from)
        .map(|keys| keys.format.document())
        .ok_or_else(|| Fault::Syntax("the entry has no keys".to_owned()))?;
    let text = std::str::from_utf8(bytes.unwrap_or_default())
        .map_err(|_| Fault::Syntax("it is not UTF-8 text".to_owned()))?;
    let had = from.map(|keys| keys.values.as_slice()).unwrap_or_default();
    let wants = to.map(|keys| keys.values.as_slice()).unwrap_or_default();

    let tree = document::read(format, text)?;
    let going: Vec<Step> = had
        .iter()
        .filter(|key| to.is_none_or(|to| to.key(&key.path).is_none()))
        .map(|key| Step {
            path: key.path.clone(),
            live: standing(&tree, format, &key.path),
            from: Some(key.value.clone()),
            to: None,
            origin: key.displaced.clone(),
        })
        .collect();
    let (undone, mut cells) = stepped(format, text, &going)?;

    let tree = document::read(format, &undone)?;
    let mut coming = Vec::new();
    for key in wants {
        let live = tree.get(&key.path)?.map(|found| found.literal(format));
        let own = from.and_then(|from| from.key(&key.path));
        coming.push(Step {
            path: key.path.clone(),
            origin: match own {
                Some(own) => own.displaced.clone(),
                None => live.clone(),
            },
            live,
            from: own.map(|own| own.value.clone()),
            to: Some(key.value.clone()),
        });
    }
    let (next, written) = stepped(format, &undone, &coming)?;
    cells.extend(written);

    let theirs: Vec<(Held, bool)> = coming
        .iter()
        .filter(|step| patch::theirs(&step.cell()))
        .filter_map(|step| Some(((step.path.clone(), step.live.clone()?), step.from.is_some())))
        .collect();
    let forsaken: Vec<Held> = going
        .iter()
        .filter(|step| patch::forsaken(&step.cell()).is_some())
        .filter_map(|step| Some((step.path.clone(), step.origin.clone()?)))
        .collect();
    let live = observed(view, bytes.is_none(), &patch::reading(&cells), &theirs);
    let keys: Vec<Key> = coming
        .into_iter()
        .filter_map(|step| {
            Some(Key {
                path: step.path,
                value: step.to?,
                displaced: step.origin,
            })
        })
        .collect();
    Ok(Reading {
        live,
        coming: keys
            .iter()
            .filter(|key| had.iter().all(|own| own.path != key.path))
            .cloned()
            .collect(),
        keys,
        theirs,
        forsaken,
        text: next,
    })
}

/// The document as the kernel's table knows a part of a file: the entry's
/// span when the switch has nothing to do, absent when only Gripsack's values
/// make way, and an object of someone else's otherwise.
fn observed(
    view: View<'_>,
    missing: bool,
    reading: &patch::Reading,
    theirs: &[(Held, bool)],
) -> Live {
    let nothing = || digest(&object("nothing", &[]));
    match (reading, view.to, view.from) {
        (patch::Reading::Met, Some(_), _) if missing => Live::Absent,
        (patch::Reading::Met, Some(to), _) => Live::Span {
            digest: digest(&to.object),
        },
        (patch::Reading::Ours, Some(_), _) => Live::Absent,
        (patch::Reading::Theirs, _, _) => {
            let keys: Vec<Held> = theirs.iter().map(|(held, _)| held.clone()).collect();
            Live::Node {
                object: digest(&object("theirs", &keys)),
                perm: 0,
            }
        }
        (patch::Reading::Ours, None, Some(from)) if !missing => Live::Span {
            digest: digest(&from.object),
        },
        (patch::Reading::Met | patch::Reading::Ours, None, _) => Live::Span { digest: nothing() },
    }
}

/// A document that holds only these keys: what is kept of a value that made
/// way.
///
/// # Errors
///
/// `NoPlace` for keys the format cannot hold together.
pub fn kept(format: KeyFormat, keys: &[Held]) -> Result<String, Fault> {
    let changes: Vec<Change> = keys
        .iter()
        .map(|(path, value)| Change {
            path: path.clone(),
            value: Some(value.clone()),
        })
        .collect();
    document::edited(format.document(), "", &changes)
}

/// The object a take-over consents to: the values in the way, as observed.
pub fn standing_in_the_way(live: &Live) -> Option<Sha256> {
    match live {
        Live::Node { object, .. } => Some(sha(object)),
        Live::Absent | Live::Stable | Live::Span { .. } | Live::Other => None,
    }
}
