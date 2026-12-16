//! `batch`: a run of steps in one call, and its waits on the display.
use crate::{Tools, done, picture::resample, text};
use serde_json::Value;
use std::{
    thread,
    time::{Duration, Instant},
};

/// How often a wait looks at the display.
const LOOK: Duration = Duration::from_millis(250);
/// The side in display pixels of the cells a wait compares, and the
/// difference in a cell's mean of any channel and the number of such cells
/// that make a change: a blinking caret or text cursor moves at most a few
/// cells, and those slightly.
const CELL: u32 = 32;
const CELL_CHANGE: u8 = 8;
const CHANGED_CELLS: usize = 4;
/// How long a display must stay unchanged to count as still.
const STILL: Duration = Duration::from_secs(1);

/// The display's cells, or `None` while it shows nothing.
fn cells(tools: &mut impl Tools, path: &str) -> Option<(u32, u32, Vec<u8>)> {
    let picture = tools.display(path).ok()?;
    let size = (picture.width.div_ceil(CELL), picture.height.div_ceil(CELL));
    let whole = (0, 0, picture.width, picture.height);
    Some((
        picture.width,
        picture.height,
        resample(&picture, whole, size),
    ))
}

fn changed(before: &Option<(u32, u32, Vec<u8>)>, after: &Option<(u32, u32, Vec<u8>)>) -> bool {
    match (before, after) {
        (Some((width, height, old)), Some((to_width, to_height, new)))
            if (width, height) == (to_width, to_height) =>
        {
            let moved = |(old, new): (&[u8], &[u8])| {
                old.iter()
                    .zip(new)
                    .any(|(&a, &b)| a.abs_diff(b) > CELL_CHANGE)
            };
            (old.chunks(3).zip(new.chunks(3)))
                .filter(|&cell| moved(cell))
                .nth(CHANGED_CELLS - 1)
                .is_some()
        }
        (None, None) => false,
        _ => true,
    }
}

/// A `wait` step: a pause, or with `until` a wait for the display to change
/// or to settle, which reports how it ended rather than failing.
fn wait(tools: &mut impl Tools, arguments: &Value, step: &Value) -> Result<Vec<Value>, String> {
    let limit = (step["seconds"].as_f64())
        .filter(|seconds| (0.0..=300.0).contains(seconds))
        .ok_or("wait takes seconds from 0 to 300")?;
    let limit = Duration::from_secs_f64(limit);
    let until = step["until"].as_str();
    if until.is_none() {
        thread::sleep(limit);
        return Ok(Vec::new());
    }
    let path = arguments["path"].as_str().ok_or("path is required")?;
    let begun = Instant::now();
    let mut last = cells(tools, path);
    let mut settled = begun;
    loop {
        let waited = begun.elapsed().as_secs_f64();
        match until {
            Some("change") if begun.elapsed() >= limit => {
                return Ok(text(format!(
                    "The display did not change in {waited:.1} s."
                )));
            }
            Some("still") if settled.elapsed() >= STILL => {
                return Ok(text(format!("The display was still after {waited:.1} s.")));
            }
            Some("still") if begun.elapsed() >= limit => {
                return Ok(text(format!(
                    "The display was still changing after {waited:.1} s."
                )));
            }
            Some("change" | "still") => {}
            _ => return Err("until is change or still".into()),
        }
        thread::sleep(LOOK);
        let now = cells(tools, path);
        if changed(&last, &now) {
            if until == Some("change") {
                let waited = begun.elapsed().as_secs_f64();
                return Ok(text(format!("The display changed after {waited:.1} s.")));
            }
            settled = Instant::now();
        }
        last = now;
    }
}

/// The tools a `batch` step may use: those that look at the guest or act on
/// its screen, and none that can lose the user's work.
pub(crate) const STEPS: [&str; 10] = [
    "click",
    "drag",
    "scroll",
    "type_text",
    "press_keys",
    "write_clipboard",
    "window_control",
    "launch",
    "screenshot",
    "windows",
];

/// Runs a `batch`'s steps in order through `tools`, stopping at the first
/// that fails, and gathers what they return.
pub fn batch(tools: &mut impl Tools, arguments: &Value) -> Result<Vec<Value>, String> {
    let steps = arguments["steps"].as_array().ok_or("steps is required")?;
    let acted = done().remove(0);
    let mut content = Vec::new();
    for (number, step) in (1..).zip(steps) {
        let name = step["tool"].as_str().unwrap_or_default();
        let outcome = match name {
            "wait" => wait(tools, arguments, step),
            name if STEPS.contains(&name) => {
                let mut step = step.clone();
                step["path"] = arguments["path"].clone();
                tools.call(name, &step)
            }
            name => Err(format!("a step cannot use {name:?}")),
        };
        match outcome {
            Ok(answer) => content.extend(answer.into_iter().filter(|item| *item != acted)),
            Err(error) => {
                return Err(format!(
                    "Step {number} ({name}) failed, after the steps before it ran: {error}"
                ));
            }
        }
    }
    if content.is_empty() {
        content = done();
    }
    Ok(content)
}
