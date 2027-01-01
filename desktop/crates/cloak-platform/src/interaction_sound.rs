//! Short, nonverbal UI feedback. Missing audio devices must never block a click.
#[derive(Clone, Copy)]
pub enum InteractionSound {
    New,
    Pin,
    Unpin,
}

impl InteractionSound {
    pub fn toggle(on: bool) -> Self {
        if on { Self::Pin } else { Self::Unpin }
    }

    fn wav(self) -> &'static [u8] {
        match self {
            Self::New => include_bytes!("../sounds/New.wav"),
            Self::Pin => include_bytes!("../sounds/Pin.wav"),
            Self::Unpin => include_bytes!("../sounds/Unpin.wav"),
        }
    }

    #[cfg(target_os = "macos")]
    pub fn play(self) {
        use objc2::{AnyThread, rc::Retained};
        use objc2_app_kit::NSSound;
        use objc2_foundation::NSData;

        thread_local! {
            static SOUNDS: [Option<Retained<NSSound>>; 3] =
                [InteractionSound::New, InteractionSound::Pin, InteractionSound::Unpin]
                    .map(|sound| NSSound::initWithData(NSSound::alloc(), &NSData::with_bytes(sound.wav())));
        }
        SOUNDS.with(|sounds| {
            if let Some(sound) = &sounds[self as usize] {
                sound.play();
            }
        });
    }

    #[cfg(target_os = "windows")]
    pub fn play(self) {
        use windows_sys::Win32::Media::Audio::{
            PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT, SND_NOSTOP,
        };
        // SAFETY: The embedded WAV has static lifetime, including during async playback.
        unsafe {
            PlaySoundW(
                self.wav().as_ptr().cast(),
                std::ptr::null_mut(),
                SND_MEMORY | SND_ASYNC | SND_NODEFAULT | SND_NOSTOP,
            );
        }
    }

    #[cfg(target_os = "linux")]
    pub fn play(self) {
        use std::io::Write;
        use std::process::{Command, Stdio};

        let _ = std::thread::Builder::new()
            .name("interface-audio".into())
            .spawn(move || {
                for player in ["/usr/bin/paplay", "/usr/bin/aplay"] {
                    if let Ok(mut child) = Command::new(player)
                        .stdin(Stdio::piped())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                    {
                        let sent = child
                            .stdin
                            .take()
                            .is_some_and(|mut input| input.write_all(self.wav()).is_ok());
                        if child.wait().is_ok_and(|s| s.success()) && sent {
                            break;
                        }
                    }
                }
            });
    }
}
