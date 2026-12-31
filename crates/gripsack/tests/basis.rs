//! Spec: docs/spec/model.md
//!
//! The completeness basis: `docs/basis/tools.toml` gives every command a type,
//! from one carrier to another, and `docs/basis/tasks.toml` the tasks they are
//! for. A task passes when a chain of tools leads from its start to its goal
//! within its bound. The chains are written down and checked, and a search
//! over all tools has to agree with them.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

const TOOLS: &str = include_str!("../../../docs/basis/tools.toml");
const TASKS: &str = include_str!("../../../docs/basis/tasks.toml");

/// The tasks of the 2.0 catalogue, G01 to G28, that this checkout does. It
/// was 1 in 1.7.4 and only grows: raise it with the tools that ship.
const SHIPPED: usize = 15;
/// The catalogue after each level: 1.7, then 2.0-M2 to 2.0-M5.
const ROADMAP: [usize; 5] = [1, 8, 17, 25, 28];

#[derive(Debug, Clone, PartialEq)]
enum Value {
    Text(String),
    Number(usize),
    Flag(bool),
    List(Vec<String>),
}

type Row = BTreeMap<String, Value>;

fn text(quoted: &str) -> String {
    let inner = quoted
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
        .unwrap_or_else(|| panic!("not a string: {quoted}"));
    assert!(!inner.contains(['"', '\\']), "an escape in {quoted}");
    inner.to_owned()
}

/// The rows of `[[table]]`: one key a line, and nothing else of TOML.
/// `scripts/check_spec.py` reads the same files with a whole TOML reader.
fn rows(source: &str, table: &str) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    for line in source.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == format!("[[{table}]]") {
            rows.push(Row::new());
            continue;
        }
        let (key, value) = line.split_once(" = ").expect(line);
        let value = match value {
            "true" => Value::Flag(true),
            "false" => Value::Flag(false),
            _ if value.starts_with('[') => Value::List(
                value
                    .trim_start_matches('[')
                    .trim_end_matches(']')
                    .split(", ")
                    .map(text)
                    .collect(),
            ),
            _ if value.starts_with('"') => Value::Text(text(value)),
            _ => Value::Number(value.parse().expect(line)),
        };
        let row = rows.last_mut().expect("a key before the first table");
        assert!(row.insert(key.to_owned(), value).is_none(), "twice: {line}");
    }
    rows
}

fn take_text(row: &mut Row, key: &str) -> String {
    match row.remove(key) {
        Some(Value::Text(text)) => text,
        other => panic!("{key} is {other:?} beside {row:?}"),
    }
}

fn take_flag(row: &mut Row, key: &str) -> Option<bool> {
    match row.remove(key) {
        Some(Value::Flag(flag)) => Some(flag),
        None => None,
        other => panic!("{key} is {other:?} beside {row:?}"),
    }
}

fn take_number(row: &mut Row, key: &str) -> Option<usize> {
    match row.remove(key) {
        Some(Value::Number(number)) => Some(number),
        None => None,
        other => panic!("{key} is {other:?} beside {row:?}"),
    }
}

#[derive(Debug, Clone)]
struct Tool {
    id: String,
    command: String,
    input: String,
    output: String,
    /// 0 when it ships today, else the place of its milestone in `ROADMAP`.
    level: usize,
    stages: usize,
    /// It scrapes prose, makes the user retype a value or edits the state
    /// directory: a way out, and in no chain.
    open: bool,
}

impl Tool {
    /// The command of `grip` it is a use of.
    fn family(&self) -> Option<&str> {
        self.command.strip_prefix("grip ")?.split(' ').next()
    }
}

#[derive(Debug)]
struct Task {
    id: String,
    start: String,
    goal: String,
    bound: usize,
    v17: bool,
    level: usize,
    chain: Vec<String>,
}

fn level(name: &str) -> usize {
    match name {
        "shipped" | "v17" => 0,
        "planned_m2" | "m2" => 1,
        "planned_m3" | "m3" => 2,
        "planned_m4" | "m4" => 3,
        "planned_m5" | "m5" => 4,
        _ => panic!("no milestone {name}"),
    }
}

fn tools() -> Vec<Tool> {
    let mut seen = BTreeSet::new();
    rows(TOOLS, "tool")
        .into_iter()
        .map(|mut row| {
            let id = take_text(&mut row, "id");
            assert!(seen.insert(id.clone()), "two tools are {id}");
            let plane = take_text(&mut row, "plane");
            assert!(["M", "H"].contains(&plane.as_str()), "{id}: plane {plane}");
            let effect = take_text(&mut row, "effect");
            assert!(
                ["read", "write", "exec"].contains(&effect.as_str()),
                "{id}: effect {effect}"
            );
            let open = [
                "scrapes_structured_prose",
                "requires_retype",
                "manual_state_edit",
            ]
            .map(|flag| take_flag(&mut row, flag).unwrap_or(false))
            .contains(&true);
            row.remove("evidence");
            row.remove("issue");
            let tool = Tool {
                command: take_text(&mut row, "command"),
                input: take_text(&mut row, "input"),
                output: take_text(&mut row, "output"),
                level: level(&take_text(&mut row, "status")),
                stages: take_number(&mut row, "stages").unwrap_or(1),
                open,
                id,
            };
            assert!(row.is_empty(), "{}: unknown keys {row:?}", tool.id);
            tool
        })
        .collect()
}

fn tasks() -> Vec<Task> {
    let mut seen = BTreeSet::new();
    rows(TASKS, "task")
        .into_iter()
        .map(|mut row| {
            let id = take_text(&mut row, "id");
            assert!(seen.insert(id.clone()), "two tasks are {id}");
            assert!(!take_text(&mut row, "title").is_empty());
            let task = Task {
                start: take_text(&mut row, "start_carrier"),
                goal: take_text(&mut row, "goal_carrier"),
                bound: take_number(&mut row, "max_k").unwrap(),
                v17: take_flag(&mut row, "expected_v17_pass").unwrap(),
                level: level(&take_text(&mut row, "target_milestone")),
                chain: match row.remove("chain") {
                    Some(Value::List(chain)) => chain,
                    other => panic!("{id}: chain {other:?}"),
                },
                id,
            };
            assert!(row.is_empty(), "{}: unknown keys {row:?}", task.id);
            task
        })
        .collect()
}

/// The fewest stages from `start` to `goal` over `tools`: breadth first by
/// stages, a tool of no stage before the others.
fn distance<'a>(
    tools: impl Iterator<Item = &'a Tool> + Clone,
    start: &str,
    goal: &str,
) -> Option<usize> {
    let mut best: BTreeMap<String, usize> = BTreeMap::from([(start.to_owned(), 0)]);
    let mut queue = VecDeque::from([start.to_owned()]);
    while let Some(at) = queue.pop_front() {
        let so_far = best[&at];
        for tool in tools.clone().filter(|tool| tool.input == at) {
            let stages = so_far + tool.stages;
            if best.get(&tool.output).is_none_or(|known| stages < *known) {
                best.insert(tool.output.clone(), stages);
                if tool.stages == 0 {
                    queue.push_front(tool.output.clone());
                } else {
                    queue.push_back(tool.output.clone());
                }
            }
        }
    }
    best.get(goal).copied()
}

/// Whether the search does `task` with what has shipped at `level`.
fn reached(task: &Task, tools: &[Tool], level: usize) -> bool {
    let usable = tools
        .iter()
        .filter(|tool| tool.level <= level && !tool.open);
    distance(usable, &task.start, &task.goal).is_some_and(|stages| stages <= task.bound)
}

fn catalogued(task: &Task) -> bool {
    task.id.starts_with('G')
}

// claim: BASIS-1
#[test]
fn the_catalogue() {
    let (tools, tasks) = (tools(), tasks());
    let named = |prefix: char, count: usize| {
        let expected: Vec<String> = (1..=count).map(|n| format!("{prefix}{n:02}")).collect();
        let found: Vec<&str> = tasks
            .iter()
            .map(|task| task.id.as_str())
            .filter(|id| id.starts_with(prefix))
            .collect();
        assert_eq!(found, expected);
    };
    named('G', 28);
    named('W', 13);

    for task in &tasks {
        assert!(task.bound <= 3, "{}", task.id);
        // The chain fits end to end, and no step of it is a way out.
        let mut at = task.start.as_str();
        let (mut stages, mut ships) = (0, 0);
        for step in &task.chain {
            let tool = tools
                .iter()
                .find(|tool| tool.id == *step)
                .unwrap_or_else(|| panic!("{}: no tool {step}", task.id));
            assert!(!tool.open, "{}: {step} is a way out", task.id);
            assert_eq!(tool.input, at, "{}: {step} does not take this", task.id);
            at = &tool.output;
            stages += tool.stages;
            ships = ships.max(tool.level);
        }
        assert_eq!(at, task.goal, "{}", task.id);
        assert!(stages <= task.bound, "{}: {stages} stages", task.id);
        // The search agrees: the task passes from the level its chain ships
        // at, and at none before.
        let first = (0..ROADMAP.len()).find(|level| reached(task, &tools, *level));
        assert_eq!(first, Some(ships), "{}", task.id);
        // That is its milestone, unless it is done already.
        assert!(ships == task.level || ships == 0, "{}", task.id);
        assert!(!task.v17 || ships == 0, "{}: 1.7.4 did it", task.id);
        assert!(task.v17 || task.level > 0, "{}: no milestone", task.id);
    }

    let passing = |level: usize| {
        tasks
            .iter()
            .filter(|task| catalogued(task) && reached(task, &tools, level))
            .count()
    };
    assert_eq!(passing(0), SHIPPED, "raise SHIPPED with what ships");
    for (level, planned) in ROADMAP.into_iter().enumerate() {
        assert_eq!(passing(level), planned.max(SHIPPED), "level {level}");
    }
    // 1.7.4, as it was: one task of the catalogue and every workflow.
    let v17 = |catalogue: bool| {
        tasks
            .iter()
            .filter(|task| catalogued(task) == catalogue && task.v17)
            .count()
    };
    assert_eq!((v17(true), v17(false)), (1, 13));
}

/// The bound and the flags are what fail a task that has some way out. With
/// neither, each of these can be done without the tool 2.0 adds for it.
// claim: BASIS-1
#[test]
fn a_way_out_does_not_count() {
    let (tools, tasks) = (tools(), tasks());
    let ways = [
        ("G21", "status.records", 4),
        ("G22", "check.records", 2),
        ("G24", "doctor.repair", 1),
    ];
    for (id, added, stages) in ways {
        let task = tasks.iter().find(|task| task.id == id).unwrap();
        assert!(task.chain.iter().any(|step| step == added), "{id}");
        let without: Vec<Tool> = tools
            .iter()
            .filter(|tool| tool.id != added)
            .cloned()
            .collect();
        let way_out = distance(without.iter(), &task.start, &task.goal);
        assert_eq!(way_out, Some(stages), "{id}");
        assert!(!reached(task, &without, ROADMAP.len() - 1), "{id}");
    }
}

// claim: BASIS-2
#[test]
fn no_command_is_redundant() {
    let (tools, tasks) = (tools(), tasks());
    let last = ROADMAP.len() - 1;
    let families: BTreeSet<&str> = tools.iter().filter_map(Tool::family).collect();
    for family in families {
        let without: Vec<Tool> = tools
            .iter()
            .filter(|tool| tool.family() != Some(family))
            .cloned()
            .collect();
        assert!(
            tasks.iter().any(|task| !reached(task, &without, last)),
            "every task can be done without `grip {family}`"
        );
    }
}

/// The search finds the fewest stages, and none where there is no way.
#[test]
fn the_search_counts_stages() {
    let tool = |id: &str, input: &str, output: &str, stages: usize| Tool {
        id: id.to_owned(),
        command: id.to_owned(),
        input: input.to_owned(),
        output: output.to_owned(),
        level: 0,
        stages,
        open: false,
    };
    let tools = [
        tool("direct", "a", "d", 3),
        tool("one", "a", "b", 1),
        tool("free", "b", "c", 0),
        tool("two", "c", "d", 1),
        tool("back", "d", "a", 1),
    ];
    assert_eq!(distance(tools.iter(), "a", "d"), Some(2));
    assert_eq!(distance(tools.iter(), "a", "e"), None);
}
