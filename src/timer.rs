//! Finds the timer resolution that makes `Sleep(1)` the most accurate on this PC, and keeps it set.
//! It does the job of MeasureSleep and SetTimerResolution from the guide.

use crate::sys::{Res, Sys};
use crate::tasks::{self, When};

/// 0.500 to 0.520 ms in steps of 0.001, in units of 100 ns. The guide lands between 0.500 and 0.508.
pub const CANDIDATES: std::ops::RangeInclusive<u32> = 500..=520;
const SAMPLES: u32 = 120;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Score {
    pub resolution: u32,
    /// How long `Sleep(1)` really took on average, in ms. 1.000 would be perfect.
    pub average: f64,
    /// How much it jumped around, in ms.
    pub jitter: f64,
}

impl Score {
    pub fn of(resolution: u32, samples: &[f64]) -> Option<Score> {
        let mut s: Vec<f64> = samples.iter().copied().filter(|v| v.is_finite()).collect();
        if s.len() < 8 {
            return None;
        }
        // The odd hiccup from something else on the PC shouldn't decide the winner.
        s.sort_by(f64::total_cmp);
        s.truncate(s.len() - s.len() / 20);
        let average = s.iter().sum::<f64>() / s.len() as f64;
        let jitter = (s.iter().map(|v| (v - average).powi(2)).sum::<f64>() / s.len() as f64).sqrt();
        Some(Score { resolution, average, jitter })
    }

    /// Lower is better: close to 1 ms and steady.
    pub fn rank(&self) -> f64 {
        (self.average - 1.0).abs() + self.jitter
    }
}

pub fn best(scores: &[Score]) -> Option<Score> {
    scores.iter().copied().min_by(|a, b| a.rank().total_cmp(&b.rank()))
}

/// Shows 5070 as "0.507 ms".
pub fn label(resolution: u32) -> String {
    format!("{:.3} ms", f64::from(resolution) / 10_000.0)
}

pub fn find(sys: &dyn Sys, mut progress: impl FnMut(usize, usize)) -> Res<Vec<Score>> {
    // The lowest value anyone asks for wins, so the background copy has to let go while this runs.
    let kept = kept(sys);
    if kept.is_some() {
        sys.stop_timer_helper();
    }
    let total = CANDIDATES.count();
    let measure = |(i, step): (usize, u32)| {
        progress(i, total);
        let resolution = step * 10;
        sys.time_sleep(resolution, SAMPLES).map(|samples| Score::of(resolution, &samples))
    };
    let scores: Res<Vec<Option<Score>>> = CANDIDATES.enumerate().map(measure).collect();
    if kept.is_some() {
        let _ = tasks::start(sys, tasks::TIMER);
    }
    let scores: Vec<Score> = scores?.into_iter().flatten().collect();
    if scores.is_empty() { Err("Windows didn't return any timings.".into()) } else { Ok(scores) }
}

/// Values Windows can work with, in units of 100 ns.
pub const RANGE: std::ops::RangeInclusive<u32> = 5000..=156_250;

/// Keeps the timer set from every startup on with the app's own background copy, or stops doing that.
pub fn keep(sys: &dyn Sys, resolution: Option<u32>, laptop: bool) -> Res<()> {
    sys.stop_timer_helper();
    match resolution {
        Some(r) => {
            let args = if laptop { format!("--timer {r} --plugged-in") } else { format!("--timer {r}") };
            tasks::create(sys, tasks::TIMER, &args, When::Startup)?;
            tasks::start(sys, tasks::TIMER)
        }
        None => tasks::remove(sys, tasks::TIMER),
    }
}

/// Reads the value back out of the scheduled task.
pub fn kept(sys: &dyn Sys) -> Option<u32> {
    let file = sys.expand(&format!(r"%SystemRoot%\System32\Tasks{}", tasks::TIMER));
    let text = crate::reg::decode_text(&sys.read_file(&file).ok()?);
    text.split("--timer ").nth(1)?.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_steadiest_value_near_one_millisecond_wins() {
        let good = Score::of(5070, &[1.01; 50]).unwrap();
        let slow = Score::of(5000, &[1.49; 50]).unwrap();
        let jumpy: Vec<f64> = (0..50).map(|i| if i % 2 == 0 { 0.8 } else { 1.2 }).collect();
        let jumpy = Score::of(5010, &jumpy).unwrap();
        assert_eq!(best(&[slow, jumpy, good]).unwrap().resolution, 5070);
        assert!(Score::of(5000, &[]).is_none());
    }

    #[test]
    fn one_hiccup_does_not_ruin_a_good_value() {
        let mut samples = vec![1.0; 99];
        samples.push(30.0);
        assert!((Score::of(5000, &samples).unwrap().average - 1.0).abs() < 0.001);
    }

    #[test]
    fn labels_match_the_guide() {
        assert_eq!(label(5080), "0.508 ms");
        assert_eq!(CANDIDATES.count(), 21);
    }
}
