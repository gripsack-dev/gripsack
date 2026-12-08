//! Spec: docs/spec/store.md
//!
//! Plan a Conda Prefix seal over the final observed tree, not the sequence
//! of package insertions. Indices name entries in the driver's private
//! table. A forest's Join nodes group siblings; balancing this grouping
//! bounds the stack across even a wide directory. The root is implicit.
use alloc::boxed::Box;

pub enum Arrival {
    SealedAlias,
    Rewritten,
    Copied,
    Generated,
    MetadataChanged,
    Unknown,
}

pub fn needs_own_sync(admitted: bool, arrival: &Arrival) -> bool {
    match arrival {
        Arrival::SealedAlias => !admitted,
        Arrival::Rewritten => true,
        Arrival::Copied | Arrival::Generated | Arrival::MetadataChanged | Arrival::Unknown => true,
    }
}

pub enum Forest {
    Empty,
    Link,
    File(usize, Arrival),
    Directory(usize, Box<Forest>),
    Join(Box<Forest>, Box<Forest>),
}

pub enum Command {
    HardenFile(usize),
    CloseDirectory(usize),
    SyncRoot,
    Publish,
}

/// Sequencing without a length counter or repeated copying of child lists.
pub enum Steps {
    None,
    One(Command),
    Then(Box<Steps>, Box<Steps>),
}

fn then(left: Steps, right: Steps) -> Steps {
    Steps::Then(Box::new(left), Box::new(right))
}

fn files(tree: &Forest, admitted: bool) -> Steps {
    match tree {
        Forest::Empty | Forest::Link => Steps::None,
        Forest::File(id, how) => {
            if needs_own_sync(admitted, how) {
                Steps::One(Command::HardenFile(*id))
            } else {
                Steps::None
            }
        }
        Forest::Directory(_, children) => files(children, admitted),
        Forest::Join(left, right) => then(files(left, admitted), files(right, admitted)),
    }
}

fn directories(tree: &Forest) -> Steps {
    match tree {
        Forest::Empty | Forest::Link | Forest::File(_, _) => Steps::None,
        Forest::Directory(id, children) => then(
            directories(children),
            Steps::One(Command::CloseDirectory(*id)),
        ),
        Forest::Join(left, right) => then(directories(left), directories(right)),
    }
}

pub fn plan(children: &Forest, admitted: bool) -> Steps {
    then(
        files(children, admitted),
        then(
            directories(children),
            then(Steps::One(Command::SyncRoot), Steps::One(Command::Publish)),
        ),
    )
}
