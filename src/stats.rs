use std::time::Duration;
#[cfg(feature = "tools")]
use std::time::Instant;

#[derive(Clone, Copy)]
pub enum Stage {
    Parse,
    Cascade,
    Shape,
    Ruby,
    Paginate,
    Run,
    Paint,
    Sheets,
    Rules,
    Dom,
    Styling,
    Tree,
    FontShaping,
    RunDocument,
    RunStyle,
    Containers,
}

#[cfg(feature = "tools")]
#[derive(Default)]
pub struct Stats {
    times: [Duration; 16],
    run_layouts: usize,
}

#[cfg(feature = "tools")]
pub struct Timer(Instant);

#[cfg(feature = "tools")]
impl Stats {
    pub fn start() -> Timer {
        Timer(Instant::now())
    }

    pub fn stop(&mut self, stage: Stage, timer: Timer) {
        self.times[stage as usize] += timer.0.elapsed();
    }

    pub fn add(&mut self, other: &Stats) {
        for (time, other) in self.times.iter_mut().zip(other.times) {
            *time += other;
        }
        self.run_layouts += other.run_layouts;
    }

    pub fn time(&self, stage: Stage) -> Duration {
        self.times[stage as usize]
    }

    pub fn count_run_layout(&mut self) {
        self.run_layouts += 1;
    }

    pub fn run_layouts(&self) -> usize {
        self.run_layouts
    }
}

#[cfg(not(feature = "tools"))]
#[derive(Default)]
pub struct Stats {}

#[cfg(not(feature = "tools"))]
pub struct Timer;

#[cfg(not(feature = "tools"))]
impl Stats {
    pub fn start() -> Timer {
        Timer
    }

    pub fn stop(&mut self, _: Stage, _: Timer) {}

    pub fn add(&mut self, _: &Stats) {}

    pub fn time(&self, _: Stage) -> Duration {
        Duration::ZERO
    }

    pub fn count_run_layout(&mut self) {}

    pub fn run_layouts(&self) -> usize {
        0
    }
}

#[cfg(feature = "tools")]
#[derive(Default)]
pub struct Unsupported(Vec<String>);

#[cfg(feature = "tools")]
impl Unsupported {
    pub fn add(&mut self, text: impl FnOnce() -> String) {
        self.0.push(text());
    }

    pub fn extend(&mut self, other: Unsupported) {
        self.0.extend(other.0);
    }

    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(String::as_str)
    }
}

#[cfg(not(feature = "tools"))]
#[derive(Default)]
pub struct Unsupported {}

#[cfg(not(feature = "tools"))]
impl Unsupported {
    pub fn add(&mut self, _: impl FnOnce() -> String) {}

    pub fn extend(&mut self, _: Unsupported) {}
}
