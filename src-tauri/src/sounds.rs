//! Look's sounds (Arcade Link SPEC §8.8): the preview opening and closing, the next file, and a file type it
//! can't preview. Link's player applies every rule (off, volume, the OS's own sound settings, bursts); Look only
//! says what happened.

use crate::config::SoundSetting;
use arcade_link::sound::{AppOverride, Sounds};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

/// Look's player, started on the first sound: the background service never loads the sound library until a
/// preview makes a sound.
#[derive(Clone)]
pub struct Player {
    cell: Arc<OnceLock<Sounds>>,
    app: Arc<Mutex<AppOverride>>,
    start: Arc<dyn Fn() -> Sounds + Send + Sync>,
}

impl Player {
    /// The player for Look, through the system's sound output; it adds Look to the Windows Sound panel when it
    /// starts.
    pub fn system(setting: &SoundSetting, data: PathBuf) -> Player {
        Player::new(
            setting,
            Arc::new(move || {
                let _ =
                    arcade_link::sound::register(crate::identity::ME, crate::identity::NAME, &data);
                Sounds::start(crate::identity::ME, &arcade_link::Locations::discover())
            }),
        )
    }

    pub fn new(setting: &SoundSetting, start: Arc<dyn Fn() -> Sounds + Send + Sync>) -> Player {
        Player {
            cell: Arc::new(OnceLock::new()),
            app: Arc::new(Mutex::new(app_override(setting))),
            start,
        }
    }

    fn get(&self) -> &Sounds {
        self.cell.get_or_init(|| {
            let s = (self.start)();
            s.set_override(*self.app.lock().unwrap_or_else(|e| e.into_inner()));
            s
        })
    }

    fn play(&self, event_id: &str) {
        self.get().play(event_id);
    }

    /// Settings changed: the next sound follows the new choices.
    pub fn set(&self, setting: &SoundSetting) {
        let app = app_override(setting);
        *self.app.lock().unwrap_or_else(|e| e.into_inner()) = app;
        if let Some(s) = self.cell.get() {
            s.set_override(app);
        }
    }

    #[cfg(test)]
    pub fn started(&self) -> bool {
        self.cell.get().is_some()
    }

    /// Waits until every sound asked for so far has been handed to the output (tests).
    #[cfg(test)]
    pub fn sync(&self) {
        if let Some(s) = self.cell.get() {
            s.sync();
        }
    }
}

/// What the page reports about a preview it mounted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Moment {
    /// ←/→ moved to another file and it is showing.
    Next,
    /// Only the info card could show the file: Look can't preview its type.
    Fail,
}

/// One sound per change of the preview. A file Look can't preview that opens the window is heard as the failure
/// alone, not as the window opening and then failing.
#[derive(Default)]
pub struct Moments {
    fail_pending: bool,
}

impl Moments {
    /// The window appeared.
    pub fn opened(&mut self, p: &Player) {
        if std::mem::take(&mut self.fail_pending) {
            p.play("look.fail");
        } else {
            p.play("look.open");
        }
    }

    /// The window was hidden.
    pub fn closed(&mut self, p: &Player) {
        self.fail_pending = false;
        p.play("look.close");
    }

    /// The page mounted a preview; `visible` is whether the window is showing yet.
    pub fn mounted(&mut self, p: &Player, moment: Moment, visible: bool) {
        match (moment, visible) {
            (Moment::Next, true) => p.play("look.next"),
            (Moment::Next, false) => {}
            (Moment::Fail, true) => p.play("look.fail"),
            (Moment::Fail, false) => self.fail_pending = true,
        }
    }
}

/// Look's own Sounds setting as Link reads it.
pub fn app_override(s: &SoundSetting) -> AppOverride {
    AppOverride {
        enabled: s.enabled,
        volume: s.volume.map(|v| v.min(100)),
        frequent: s.frequent,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arcade_link::sound::testing::Recorder;
    use arcade_link::sound::{Options, OsGates};
    use std::time::{Duration, Instant};

    fn player(tag: &str, setting: &SoundSetting) -> (Recorder, Player) {
        let rec = Recorder::default();
        let (r, tag) = (rec.clone(), tag.to_string());
        let p = Player::new(
            setting,
            Arc::new(move || {
                let dir =
                    std::env::temp_dir().join(format!("look-sounds-{tag}-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&dir);
                let options = Options {
                    started: Instant::now() - Duration::from_secs(5),
                    os: OsGates::default,
                    ..Options::default()
                };
                Sounds::with(
                    "arcade.look",
                    &arcade_link::Locations::under(&dir),
                    Box::new(r.clone()),
                    options,
                )
            }),
        );
        (rec, p)
    }

    fn clips(rec: &Recorder) -> Vec<String> {
        rec.events().into_iter().map(|e| e.0).collect()
    }

    fn gap() {
        std::thread::sleep(Duration::from_millis(110));
    }

    #[test]
    fn preview_cycle() {
        let (rec, p) = player("cycle", &SoundSetting::default());
        let mut m = Moments::default();
        m.opened(&p);
        for _ in 0..2 {
            gap();
            m.mounted(&p, Moment::Next, true);
        }
        gap();
        m.closed(&p);
        p.sync();
        assert_eq!(clips(&rec), ["pop", "nav", "nav", "dip"]);
    }

    #[test]
    fn unsupported() {
        let (rec, p) = player("unsupported", &SoundSetting::default());
        let mut m = Moments::default();
        m.mounted(&p, Moment::Fail, false);
        m.opened(&p);
        p.sync();
        assert_eq!(
            clips(&rec),
            ["none"],
            "the failure replaces the opening sound"
        );
        gap();
        // Stepping onto a file it can't preview: the failure, not the step.
        m.mounted(&p, Moment::Fail, true);
        gap();
        m.closed(&p);
        gap();
        m.opened(&p);
        p.sync();
        assert_eq!(clips(&rec), ["none", "none", "dip", "pop"]);
    }

    #[test]
    fn a_closed_preview_forgets_its_failure() {
        let (rec, p) = player("forget", &SoundSetting::default());
        let mut m = Moments::default();
        m.mounted(&p, Moment::Fail, false);
        m.closed(&p);
        gap();
        m.opened(&p);
        p.sync();
        assert_eq!(clips(&rec), ["dip", "pop"]);
    }

    #[test]
    fn starts_on_the_first_sound_only() {
        let (rec, p) = player("lazy", &SoundSetting::default());
        let mut m = Moments::default();
        m.mounted(&p, Moment::Next, false);
        m.mounted(&p, Moment::Fail, false);
        assert!(
            !p.started(),
            "nothing to hear leaves the sound library unloaded"
        );
        p.set(&SoundSetting {
            volume: Some(30),
            ..SoundSetting::default()
        });
        m.opened(&p);
        p.sync();
        let events = rec.events();
        assert_eq!(events.len(), 1);
        assert!((events[0].1 - 0.3).abs() < 0.05, "{}", events[0].1);
    }
}
