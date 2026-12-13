//! The main window opens where you left it, at the size you left it. The first
//! time (or if that spot is off every screen now), it fills most of the screen.
//! Saved in the app's data folder as `window.txt`: x y width height maximised,
//! in points.
use std::path::{Path, PathBuf};

/// Where and how big the window is, in points (logical pixels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub maximised: bool,
}

pub const MIN_SIZE: [f64; 2] = [740., 480.];

fn file(root: &Path) -> PathBuf {
    root.join("window.txt")
}

pub fn load(root: &Path) -> Option<Placement> {
    let text = std::fs::read_to_string(file(root)).ok()?;
    let mut parts = text.split_whitespace();
    let mut number = || parts.next()?.parse::<f64>().ok().filter(|v| v.is_finite());
    let (x, y, width, height) = (number()?, number()?, number()?, number()?);
    let maximised = number().is_some_and(|m| m != 0.);
    Some(Placement {
        x,
        y,
        width,
        height,
        maximised,
    })
}

pub fn save(root: &Path, p: Placement) -> std::io::Result<()> {
    std::fs::create_dir_all(root)?;
    std::fs::write(
        file(root),
        format!(
            "{:.0} {:.0} {:.0} {:.0} {}\n",
            p.x,
            p.y,
            p.width,
            p.height,
            u8::from(p.maximised)
        ),
    )
}

/// A screen's top-left corner and size, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Screen {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// The saved placement if its title bar is still on one of `screens`
/// (shrunk to fit that screen), otherwise most of the main screen, centred.
pub fn choose(saved: Option<Placement>, screens: &[Screen]) -> Option<Placement> {
    if let Some(p) = saved {
        // The middle of the title bar must be on a screen, or the window
        // could open where it can't be grabbed.
        let grab = (p.x + p.width / 2., p.y + 14.);
        if let Some(s) = screens.iter().find(|s| {
            (s.x..s.x + s.width).contains(&grab.0) && (s.y..s.y + s.height).contains(&grab.1)
        }) {
            // Clamp to the screen even when it is smaller than the window minimum.
            let width = p.width.max(MIN_SIZE[0]).min(s.width);
            let height = p.height.max(MIN_SIZE[1]).min(s.height);
            return Some(Placement {
                x: p.x.clamp(s.x, s.x + (s.width - width)),
                y: p.y.clamp(s.y, s.y + (s.height - height)),
                width,
                height,
                ..p
            });
        }
    }
    let s = screens.first()?;
    let width = (s.width * 0.88).max(MIN_SIZE[0]).min(s.width);
    let height = (s.height * 0.86).max(MIN_SIZE[1]).min(s.height);
    Some(Placement {
        x: s.x + (s.width - width) / 2.,
        y: s.y + (s.height - height) / 2.,
        width,
        height,
        maximised: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAPTOP: Screen = Screen {
        x: 0.,
        y: 0.,
        width: 1512.,
        height: 945.,
    };

    #[test]
    fn a_screen_smaller_than_the_minimum_window_does_not_crash() {
        let small = Screen { x: 0.3, y: 0.4, width: 540., height: 400. };
        let saved = Placement { x: 10., y: 10., width: 500., height: 300., maximised: false };
        let p = choose(Some(saved), &[small]).unwrap();
        assert_eq!((p.x, p.y, p.width, p.height), (small.x, small.y, 540., 400.));
    }

    #[test]
    fn first_time_it_fills_most_of_the_screen() {
        let p = choose(None, &[LAPTOP]).unwrap();
        assert!(p.width > 1300. && p.height > 800., "{p:?}");
        assert!((p.x + p.width / 2. - 756.).abs() < 1.);
    }

    #[test]
    fn a_saved_spot_comes_back_unless_its_screen_is_gone() {
        let root = std::env::temp_dir().join(format!("cascade-window-{}", std::process::id()));
        let left = Placement {
            x: 120.,
            y: 60.,
            width: 1100.,
            height: 760.,
            maximised: true,
        };
        save(&root, left).unwrap();
        assert_eq!(load(&root), Some(left));
        assert_eq!(choose(load(&root), &[LAPTOP]), Some(left));
        // Last on an external display that's unplugged now: back to the laptop.
        let away = Placement { x: 3000., ..left };
        let p = choose(Some(away), &[LAPTOP]).unwrap();
        assert!(p.x < LAPTOP.width && !p.maximised);
        // Bigger than the screen it's on: shrunk to fit.
        let huge = Placement { x: -1000., y: 0., width: 4000., height: 3000., ..left };
        let p = choose(Some(huge), &[LAPTOP]).unwrap();
        assert_eq!((p.x, p.y, p.width, p.height), (0., 0., LAPTOP.width, LAPTOP.height));
        let _ = std::fs::remove_dir_all(root);
    }
}
