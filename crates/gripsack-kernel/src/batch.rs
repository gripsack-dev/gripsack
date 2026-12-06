//! Spec: docs/spec/store.md
//! Experimental decision proposed in #649. No production caller.

/// The next safe operation for a single batch, read from left to right.
pub enum Command {
    FlushTrees,
    PublishNames,
    CloseRoots,
    FlushNamesAndModes,
    WriteGeneration,
}

/// Each flag is evidence from a successful observation or barrier for all
/// objects in the batch. A failed operation cannot advance the corresponding flag.
pub fn next(
    trees_durable: bool,
    names_visible: bool,
    roots_closed: bool,
    names_durable: bool,
) -> Command {
    if !trees_durable {
        Command::FlushTrees
    } else if !names_visible {
        Command::PublishNames
    } else if !roots_closed {
        Command::CloseRoots
    } else if !names_durable {
        Command::FlushNamesAndModes
    } else {
        Command::WriteGeneration
    }
}
