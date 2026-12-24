//! Win32PrioritySeparation: how long each program gets the CPU, and how much of a head start the
//! window you're using gets.
//!
//! The value is six bits. Two say long or short turns, two say whether the active window gets longer
//! ones, and two say how much. Reading the bits means any value can be explained, not just the ones
//! in the list.

use crate::reg::{Data, Key};
use crate::sys::{Res, Sys};

pub const NAME: &str = "Win32PrioritySeparation";
pub const DEFAULT: u32 = 0x02;

pub fn key() -> Key {
    Key::lm(r"SYSTEM\CurrentControlSet\Control\PriorityControl")
}

/// From this build on (24H2), Windows measures turns in much smaller steps.
const FINE_STEPS_BUILD: u32 = 26100;

pub struct Choice {
    pub value: u32,
    pub title: &'static str,
    pub text: &'static str,
    /// Shown right away instead of behind "More values".
    pub main: bool,
}

/// Every choice does something different on at least one Windows 11 version. Values that decode to
/// the same thing as one of these aren't listed.
pub const CHOICES: [Choice; 14] = [
    Choice {
        value: 0x16,
        title: "Nicholas's pick",
        text: "Long turns, and the game gets three times more.",
        main: true,
    },
    Choice {
        value: 0x2A,
        title: "Short and equal",
        text: "Everyone gets the same short turn. The guide's pick for 8 cores or more.",
        main: true,
    },
    Choice {
        value: 0x28,
        title: "Short, equal, no head start",
        text: "Like 2A, but the active window's threads don't jump the line.",
        main: true,
    },
    Choice {
        value: 0x26,
        title: "Windows' Programs mode",
        text: "What Windows writes when you pick Programs in its performance options. Good with lots of apps open.",
        main: true,
    },
    Choice { value: 0x1A, title: "Long and equal", text: "Same long turn for everyone. Fewest switches.", main: true },
    Choice {
        value: 0x18,
        title: "Windows' Services mode",
        text: "What Windows writes when you pick Background services. Like 1A, but with no head start.",
        main: true,
    },
    Choice {
        value: 0x14,
        title: "Long, no head start",
        text: "Long variable turns, with the active window treated like the rest.",
        main: true,
    },
    Choice {
        value: 0x02,
        title: "Windows default",
        text: "What Windows 11 ships with. Works the same as 26.",
        main: true,
    },
    Choice { value: 0x29, title: "Short and equal, small head start", text: "Between 28 and 2A.", main: false },
    Choice { value: 0x19, title: "Long and equal, small head start", text: "Between 18 and 1A.", main: false },
    Choice { value: 0x15, title: "Long, double for the game", text: "Between 14 and 16.", main: false },
    Choice { value: 0x25, title: "Short, double for the game", text: "Between 24 and 26.", main: false },
    Choice { value: 0x24, title: "Shortest turns", text: "Short turns for everyone and no head start.", main: false },
    Choice {
        value: 0x03,
        title: "Default, spelled differently",
        text: "In the guide as a value that felt good. It decodes to the same thing as 02.",
        main: false,
    },
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Meaning {
    pub long: bool,
    /// The active window's turns can be longer than everyone else's.
    pub variable: bool,
    /// 0, 1 or 2 extra priority levels for the active window's threads when they wake up.
    pub boost: u32,
}

/// Reads the bits the way the kernel does. Windows 11 on a normal PC treats "not set" as short and
/// variable.
pub fn decode(value: u32) -> Meaning {
    let long = matches!((value >> 4) & 3, 1);
    let variable = !matches!((value >> 2) & 3, 2);
    Meaning { long, variable, boost: (value & 3).min(2) }
}

/// Turn lengths in milliseconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Turns {
    Same(f32),
    Split {
        front: f32,
        back: f32,
    },
    /// Since 24H2, Windows sets variable turns per thread: about 31 ms for important ones, 16 ms
    /// for medium ones and 2 ms for background ones.
    Auto,
}

impl Meaning {
    /// Turn length in quantum units for the active window and for everything else.
    pub fn units(self) -> (u32, u32) {
        match (self.long, self.variable) {
            (false, true) => ([6, 12, 18][self.boost as usize], 6),
            (true, true) => ([12, 24, 36][self.boost as usize], 12),
            (false, false) => (18, 18),
            (true, false) => (36, 36),
        }
    }

    /// How long a turn lasts on this version of Windows.
    pub fn turns(self, build: u32) -> Turns {
        let (front, back) = self.units();
        // A clock tick is 15.625 ms. It's worth 3 units on 23H2 and older, 18 units since 24H2.
        let unit = if build >= FINE_STEPS_BUILD { 15.625 / 18.0 } else { 15.625 / 3.0 };
        if self.variable && build >= FINE_STEPS_BUILD {
            Turns::Auto
        } else if front == back {
            Turns::Same(front as f32 * unit)
        } else {
            Turns::Split { front: front as f32 * unit, back: back as f32 * unit }
        }
    }

    pub fn sentence(self) -> String {
        let length = if self.long { "Long" } else { "Short" };
        let share = match (self.variable, self.boost) {
            (false, _) => "same for every program",
            (true, 0) => "same for every program",
            (true, 1) => "double for the active window",
            (true, _) => "triple for the active window",
        };
        let boost = match self.boost {
            0 => "no head start",
            1 => "small head start",
            _ => "full head start",
        };
        format!("{length} turns, {share}, {boost}")
    }
}

/// Other values in the list that act the same as this one on this version of Windows.
pub fn twins(value: u32, build: u32) -> Vec<u32> {
    let me = decode(value);
    CHOICES
        .iter()
        .map(|c| c.value)
        .filter(|v| *v != value)
        .filter(|v| {
            let other = decode(*v);
            other.turns(build) == me.turns(build) && other.boost == me.boost
        })
        .collect()
}

pub fn read(sys: &dyn Sys) -> Option<u32> {
    sys.dword(&key(), NAME)
}

/// Windows picks this up right away, no restart needed.
pub fn write(sys: &dyn Sys, value: u32) -> Res<()> {
    if value > 0x3F {
        return Err("The highest value that means anything is 3F.".into());
    }
    sys.set(&key(), NAME, &Data::Dword(value))
}

/// Accepts "16", "0x16" or "2a". Everyone writes these in hex, so there's no guessing at decimal.
pub fn parse_hex(text: &str) -> Result<u32, String> {
    let digits = text.trim().trim_start_matches("0x").trim_start_matches("0X");
    match u32::from_str_radix(digits, 16) {
        Ok(v) if v <= 0x3F => Ok(v),
        Ok(_) => Err("Use a hex value from 0 to 3F.".into()),
        Err(_) => Err("That isn't a hex number. Try something like 16 or 2A.".into()),
    }
}

/// The advice from the guide. It matters less on 24H2, where only fixed values behave differently.
pub fn advice(strong_cpu: bool) -> &'static str {
    if strong_cpu {
        "Nicholas's guide suggests 2A for CPUs with 8 or more cores. On his own 7800X3D, 16 felt best."
    } else {
        "Nicholas's guide suggests trying 16 and 26 on CPUs with fewer than 8 cores."
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values_decode_to_the_documented_turn_lengths() {
        for (value, front, back) in [
            (0x02, 18, 6),
            (0x26, 18, 6),
            (0x03, 18, 6),
            (0x16, 36, 12),
            (0x15, 24, 12),
            (0x14, 12, 12),
            (0x24, 6, 6),
            (0x25, 12, 6),
            (0x28, 18, 18),
            (0x29, 18, 18),
            (0x2A, 18, 18),
            (0x18, 36, 36),
            (0x19, 36, 36),
            (0x1A, 36, 36),
        ] {
            assert_eq!(decode(value).units(), (front, back), "0x{value:02X}");
        }
        assert_eq!(decode(0x2A).boost, 2);
        assert_eq!(decode(0x28).boost, 0);
    }

    #[test]
    fn turn_lengths_depend_on_the_windows_version() {
        assert_eq!(decode(0x16).turns(22631), Turns::Split { front: 187.5, back: 62.5 });
        assert_eq!(decode(0x2A).turns(22631), Turns::Same(93.75));
        assert_eq!(decode(0x2A).turns(26100), Turns::Same(15.625));
        assert_eq!(decode(0x18).turns(26200), Turns::Same(31.25));
        assert_eq!(decode(0x16).turns(26200), Turns::Auto);
        assert_eq!(twins(0x16, 26200), [0x26, 0x02, 0x03]);
        assert!(twins(0x16, 22631).is_empty());
        assert_eq!(twins(0x26, 22631), [0x02, 0x03]);
    }

    #[test]
    fn the_list_has_the_requested_values_and_no_repeats() {
        let values: Vec<u32> = CHOICES.iter().map(|c| c.value).collect();
        for v in [0x16, 0x2A, 0x28, 0x26, 0x03, DEFAULT] {
            assert!(values.contains(&v));
        }
        let mut unique = values.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), values.len());
        assert_eq!(CHOICES[0].value, 0x16);
    }

    #[test]
    fn typed_values_are_read_as_hex() {
        assert_eq!(parse_hex("16"), Ok(0x16));
        assert_eq!(parse_hex(" 0x2a "), Ok(0x2A));
        assert!(parse_hex("40").is_err());
        assert!(parse_hex("hello").is_err());
    }
}
