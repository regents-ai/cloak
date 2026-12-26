//! Standalone macOS on-device Apple Speech dictation helper (`cloak-dictate`).
//!
//! Retains the CLI, stdout/stderr protocol,
//! exit codes, macOS TCC consent flow, audio capture, WAV transcription, strict
//! on-device recognition (zero cloud audio), and clean cancellation semantics.

#[cfg(not(target_os = "macos"))]
compile_error!("cloak-dictate only builds on macOS");

#[cfg(not(target_os = "macos"))]
fn main() {}

#[cfg(target_os = "macos")]
fn main() {
    macos::run();
}

#[cfg(target_os = "macos")]
mod macos {
    use std::ffi::OsStr;
    use std::io::{self, Read, Write};
    use std::mem::MaybeUninit;
    use std::path::Path;
    use std::ptr::NonNull;
    use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
    use std::time::{Duration, Instant};

    use block2::RcBlock;
    use dispatch2::{
        _dispatch_source_type_signal, DispatchObject, DispatchQoS, DispatchQueue,
        DispatchQueueAttr, DispatchRetained, DispatchSource, DispatchTime, GlobalQueueIdentifier,
    };
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{AnyObject, Bool, NSObjectProtocol, ProtocolObject};
    use objc2::{AnyThread, Message, sel};
    use objc2_foundation::{
        NSDate, NSDefaultRunLoopMode, NSError, NSLocale, NSNotification, NSNotificationCenter,
        NSRunLoop, NSString, NSURL,
    };

    use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
    use objc2_avf_audio::{
        AVAudioEngine, AVAudioEngineConfigurationChangeNotification, AVAudioPCMBuffer, AVAudioTime,
    };
    use objc2_speech::{
        SFSpeechAudioBufferRecognitionRequest, SFSpeechRecognitionRequest,
        SFSpeechRecognitionResult, SFSpeechRecognitionTask, SFSpeechRecognizer,
        SFSpeechRecognizerAuthorizationStatus as SpeechAuthStatus, SFSpeechURLRecognitionRequest,
    };

    const AUTH_TIMEOUT: Duration = Duration::from_secs(30);
    const RUN_LOOP_SLICE: Duration = Duration::from_millis(50);
    const CLEAN_STOP_GRACE_NS: i64 = 1_500_000_000;
    const TAP_BUFFER_FRAMES: u32 = 2048;

    fn configure_request(request: &SFSpeechRecognitionRequest, partial: bool) {
        // SAFETY: The caller owns a fresh, unsubmitted request. Punctuation requires macOS 13.
        unsafe {
            request.setRequiresOnDeviceRecognition(true);
            request.setShouldReportPartialResults(partial);
            if request.respondsToSelector(sel!(setAddsPunctuation:)) {
                request.setAddsPunctuation(true);
            }
        }
    }

    /// Moves an owned Objective-C `Retained<T>` across threads under exclusive
    /// synchronization (serial `DispatchQueue` / `Mutex`, never `Sync`).
    struct SendRetained<T: Message>(Retained<T>);

    // SAFETY: `SendRetained<T>` is `Send` only (not `Sync`). Wrapped objects are
    // accessed exclusively under a `Mutex` on our serial queue, except the audio
    // tap's retained `SFSpeechAudioBufferRecognitionRequest`, whose
    // `appendAudioPCMBuffer:` Apple documents as callable from `AVAudioNode` tap
    // threads while `endAudio` is only called after removing the tap and stopping
    // the engine.
    unsafe impl Send for SendRetained<AVAudioEngine> {}
    unsafe impl Send for SendRetained<SFSpeechRecognizer> {}
    unsafe impl Send for SendRetained<SFSpeechRecognitionTask> {}
    unsafe impl Send for SendRetained<SFSpeechAudioBufferRecognitionRequest> {}
    unsafe impl Send for SendRetained<SFSpeechURLRecognitionRequest> {}
    unsafe impl Send for SendRetained<ProtocolObject<dyn NSObjectProtocol>> {}

    impl<T: Message> AsRef<T> for SendRetained<T> {
        fn as_ref(&self) -> &T {
            &self.0
        }
    }

    fn lock_unpoison<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
        mutex.lock().unwrap_or_else(PoisonError::into_inner)
    }

    struct WaitBox<T> {
        state: Mutex<(bool, T)>,
        ready: Condvar,
    }

    impl<T: Copy> WaitBox<T> {
        fn new(initial: T) -> Self {
            Self {
                state: Mutex::new((false, initial)),
                ready: Condvar::new(),
            }
        }

        fn complete(&self, new_value: T) {
            let mut guard = lock_unpoison(&self.state);
            guard.1 = new_value;
            guard.0 = true;
            self.ready.notify_all();
        }

        fn is_done(&self) -> bool {
            lock_unpoison(&self.state).0
        }

        fn wait_slice(&self, duration: Duration) {
            let guard = lock_unpoison(&self.state);
            if !guard.0 {
                let _ = self.ready.wait_timeout(guard, duration);
            }
        }

        fn current(&self) -> T {
            lock_unpoison(&self.state).1
        }
    }

    fn write_stdout(text: &str) {
        let mut out = io::stdout().lock();
        let _ = out.write_all(text.as_bytes());
        let _ = out.flush();
    }

    fn write_stderr(message: &str) {
        let mut err = io::stderr().lock();
        let _ = err.write_all(message.as_bytes());
        if !message.ends_with('\n') {
            let _ = err.write_all(b"\n");
        }
        let _ = err.flush();
    }

    fn fail_and_exit(message: &str, code: i32) -> ! {
        write_stderr(message);
        std::process::exit(code);
    }

    fn sanitize_single_line(text: &str) -> String {
        text.replace("\r\n", " ")
            .replace(['\n', '\r'], " ")
            .trim()
            .to_owned()
    }

    fn stdin_is_pipe_or_socket() -> bool {
        let mut st = MaybeUninit::<libc::stat>::zeroed();
        // SAFETY: `st.as_mut_ptr()` is valid writable `libc::stat` storage and
        // `STDIN_FILENO` is a valid standard file descriptor.
        if unsafe { libc::fstat(libc::STDIN_FILENO, st.as_mut_ptr()) } != 0 {
            return false;
        }
        // SAFETY: `fstat` succeeded, so `st` is initialized.
        let kind = unsafe { st.assume_init() }.st_mode & libc::S_IFMT;
        kind == libc::S_IFIFO || kind == libc::S_IFSOCK
    }

    fn pump_main_run_loop_until<T: Copy>(wait_box: &WaitBox<T>, timeout: Duration) {
        let deadline = Instant::now() + timeout;
        let run_loop = NSRunLoop::mainRunLoop();
        // SAFETY: `NSDefaultRunLoopMode` is an immutable Foundation constant valid
        // for the entire process lifetime.
        let mode = unsafe { NSDefaultRunLoopMode };
        while !wait_box.is_done() {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let slice = RUN_LOOP_SLICE.min(deadline - now);
            let handled = autoreleasepool(|_| {
                let until = NSDate::dateWithTimeIntervalSinceNow(slice.as_secs_f64());
                run_loop.runMode_beforeDate(mode, &until)
            });
            if !handled && !wait_box.is_done() {
                wait_box.wait_slice(slice);
            }
        }
    }

    fn wait_for_auth<T: Copy + Send + 'static>(
        initial: T,
        trigger: impl FnOnce(Arc<WaitBox<T>>),
    ) -> T {
        let wait_box = Arc::new(WaitBox::new(initial));
        trigger(Arc::clone(&wait_box));
        pump_main_run_loop_until(&wait_box, AUTH_TIMEOUT);
        wait_box.current()
    }

    fn speech_authorization(interactive: bool) -> SpeechAuthStatus {
        // SAFETY: Read-only query on the main thread, before any recognition task.
        let current = unsafe { SFSpeechRecognizer::authorizationStatus() };
        if !interactive || current != SpeechAuthStatus::NotDetermined {
            return current;
        }
        wait_for_auth(SpeechAuthStatus::NotDetermined, |wait_box| {
            let block: RcBlock<dyn Fn(SpeechAuthStatus)> =
                RcBlock::new(move |status| wait_box.complete(status));
            // SAFETY: The copied block owns its thread-safe completion state.
            unsafe { SFSpeechRecognizer::requestAuthorization(&block) };
        })
    }

    fn request_microphone_authorization() -> AVAuthorizationStatus {
        // SAFETY: `AVMediaTypeAudio` is an immutable `NSString` constant exported
        // by `AVFoundation.framework` for the process lifetime.
        let Some(media_type) = (unsafe { AVMediaTypeAudio }) else {
            return AVAuthorizationStatus::Restricted;
        };
        // SAFETY: Only the documented audio media type is passed to AVFoundation.
        let current = unsafe { AVCaptureDevice::authorizationStatusForMediaType(media_type) };
        if current != AVAuthorizationStatus::NotDetermined {
            return current;
        }
        wait_for_auth(AVAuthorizationStatus::NotDetermined, |wait_box| {
            let block: RcBlock<dyn Fn(Bool)> = RcBlock::new(move |granted: Bool| {
                let status = if granted.as_bool() {
                    AVAuthorizationStatus::Authorized
                } else {
                    AVAuthorizationStatus::Denied
                };
                wait_box.complete(status);
            });
            // SAFETY: Audio is a valid media type and the copied block owns its completion state.
            unsafe {
                AVCaptureDevice::requestAccessForMediaType_completionHandler(media_type, &block)
            };
        })
    }

    fn make_on_device_recognizer() -> Retained<SFSpeechRecognizer> {
        let preferred = NSLocale::currentLocale();
        let fallback = NSLocale::localeWithLocaleIdentifier(&NSString::from_str("en-US"));
        let mut candidates = Vec::new();
        for locale in [&preferred, &fallback] {
            // SAFETY: Main thread, live locales, fresh recognizers not yet running.
            let Some(recognizer) = (unsafe {
                SFSpeechRecognizer::initWithLocale(SFSpeechRecognizer::alloc(), locale)
            }) else {
                continue;
            };
            let language = unsafe { recognizer.locale() }
                .localeIdentifier()
                .to_string();
            let available = unsafe { recognizer.isAvailable() };
            if available && unsafe { recognizer.supportsOnDeviceRecognition() } {
                return recognizer;
            }
            if !candidates.iter().any(|(id, _)| id == &language) {
                candidates.push((language, available));
            }
        }
        if candidates.is_empty() {
            fail_and_exit(
                "Apple Speech recognizer could not be initialized on this Mac.",
                4,
            );
        }
        if candidates.iter().all(|(_, available)| !available) {
            fail_and_exit(
                "Apple Speech recognition is currently unavailable on this Mac. \
                 Check Dictation in System Settings > Keyboard.",
                4,
            );
        }
        let tried = candidates
            .iter()
            .map(|(id, _)| id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        fail_and_exit(
            &format!(
                "On-device Apple Speech recognition is not installed for ({tried}). \
                 Enable on-device Dictation in System Settings > Keyboard \
                 (Cloak never uploads cloud audio)."
            ),
            4,
        );
    }

    fn ensure_speech_authorized(interactive: bool) {
        match speech_authorization(interactive) {
            SpeechAuthStatus::Authorized => {}
            SpeechAuthStatus::Restricted => fail_and_exit(
                "Speech Recognition is restricted by macOS policy on this Mac.",
                2,
            ),
            SpeechAuthStatus::Denied => fail_and_exit(
                "Speech Recognition permission was denied. Enable Speech Recognition for \
                 Cloak in System Settings > Privacy & Security > Speech Recognition.",
                2,
            ),
            SpeechAuthStatus::NotDetermined => fail_and_exit(
                "Speech Recognition permission request timed out or was not granted.",
                2,
            ),
            _ => fail_and_exit(
                "Speech Recognition permission is unavailable on this Mac.",
                2,
            ),
        }
    }

    fn ensure_microphone_authorized() {
        match request_microphone_authorization() {
            AVAuthorizationStatus::Authorized => {}
            AVAuthorizationStatus::Restricted => fail_and_exit(
                "Microphone access is restricted by macOS policy on this Mac.",
                3,
            ),
            AVAuthorizationStatus::Denied => fail_and_exit(
                "Microphone permission was denied. Enable Microphone access for Cloak \
                 in System Settings > Privacy & Security > Microphone.",
                3,
            ),
            AVAuthorizationStatus::NotDetermined => fail_and_exit(
                "Microphone permission request timed out or was not granted.",
                3,
            ),
            _ => fail_and_exit("Microphone access is unavailable on this Mac.", 3),
        }
    }

    fn make_signal_source(
        sig: libc::c_int,
        queue: &DispatchQueue,
        handler: impl Fn() + Send + Sync + 'static,
    ) -> DispatchRetained<DispatchSource> {
        // SAFETY: Setting `SIG_IGN` before creating a `DISPATCH_SOURCE_TYPE_SIGNAL`
        // source is required by libdispatch so the default disposition does not
        // terminate the process before GCD delivers the signal on `queue`.
        unsafe { libc::signal(sig, libc::SIG_IGN) };

        // SAFETY: `_dispatch_source_type_signal` is an immutable static descriptor
        // exported by libSystem; `sig` is a positive signal number, `mask` is 0,
        // and `queue` is a valid serial `DispatchQueue`.
        let source = unsafe {
            let source_type = (&raw const _dispatch_source_type_signal).cast_mut();
            DispatchSource::new(source_type, sig as usize, 0, Some(queue))
        };

        let block: RcBlock<dyn Fn()> = RcBlock::new(handler);
        // SAFETY: `source` is a valid inactive `DispatchSource`; `RcBlock::as_ptr`
        // points to a heap block that libdispatch copies (`Block_copy`) internally.
        // The closure is `'static` + `Send + Sync` with no borrowed references.
        unsafe { source.set_event_handler_with_block(RcBlock::as_ptr(&block)) };
        source.activate();
        source
    }

    fn install_signal_pair(
        queue: &DispatchQueue,
        handler: impl Fn() + Send + Sync + Clone + 'static,
    ) -> (
        DispatchRetained<DispatchSource>,
        DispatchRetained<DispatchSource>,
    ) {
        let term = make_signal_source(libc::SIGTERM, queue, handler.clone());
        let intr = make_signal_source(libc::SIGINT, queue, handler);
        (term, intr)
    }

    /// Synchronously extracts owned Rust strings inside Apple's callback so no raw
    /// Objective-C pointers escape the callback frame or cross threads.
    fn make_recognition_block(
        on_event: impl Fn(Option<(String, bool)>, Option<String>) + 'static,
    ) -> RcBlock<dyn Fn(*mut SFSpeechRecognitionResult, *mut NSError)> {
        RcBlock::new(
            move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
                let (parsed_result, parsed_error) = autoreleasepool(|_| {
                    // SAFETY: `SFSpeechRecognizer`'s `resultHandler` passes pointers
                    // that are either null or valid Objective-C instances for the
                    // duration of this callback invocation.
                    let parsed_result = unsafe { result.as_ref() }.map(|res| unsafe {
                        let text = res.bestTranscription().formattedString().to_string();
                        (text, res.isFinal())
                    });
                    let parsed_error =
                        unsafe { error.as_ref() }.map(|err| err.localizedDescription().to_string());
                    (parsed_result, parsed_error)
                });
                on_event(parsed_result, parsed_error);
            },
        )
    }

    // --- Live streaming dictation (`--stream`) ---

    struct LiveState {
        engine: SendRetained<AVAudioEngine>,
        request: SendRetained<SFSpeechAudioBufferRecognitionRequest>,
        task: Option<SendRetained<SFSpeechRecognitionTask>>,
        config_observer: Option<SendRetained<ProtocolObject<dyn NSObjectProtocol>>>,
        term_source: Option<DispatchRetained<DispatchSource>>,
        int_source: Option<DispatchRetained<DispatchSource>>,
        stop_requested: bool,
        finished: bool,
        emitted_final: bool,
        last_transcript: String,
    }

    struct LiveStreamSession {
        state_queue: DispatchRetained<DispatchQueue>,
        state: Mutex<LiveState>,
    }

    impl LiveStreamSession {
        fn start(recognizer: &Retained<SFSpeechRecognizer>) -> Arc<Self> {
            // SAFETY: New request made after microphone and speech consent.
            let request = unsafe { SFSpeechAudioBufferRecognitionRequest::new() };
            configure_request(&request, true);

            let engine = start_audio_capture(&request);
            let state_queue =
                DispatchQueue::new("sh.regents.cloak.dictate.state", DispatchQueueAttr::SERIAL);
            let session = Arc::new(Self {
                state_queue,
                state: Mutex::new(LiveState {
                    engine: SendRetained(engine),
                    request: SendRetained(request),
                    task: None,
                    config_observer: None,
                    term_source: None,
                    int_source: None,
                    stop_requested: false,
                    finished: false,
                    emitted_final: false,
                    last_transcript: String::new(),
                }),
            });

            let session_start = Arc::clone(&session);
            let recognizer_start = SendRetained(recognizer.clone());
            session.state_queue.exec_sync(move || {
                let mut state = lock_unpoison(&session_start.state);
                state.config_observer = Some(install_config_observer(
                    &state.engine.0,
                    Arc::downgrade(&session_start),
                ));

                let weak_sig = Arc::downgrade(&session_start);
                let (term, intr) = install_signal_pair(&session_start.state_queue, move || {
                    if let Some(sess) = weak_sig.upgrade() {
                        sess.request_clean_stop_on_queue();
                    }
                });
                state.term_source = Some(term);
                state.int_source = Some(intr);

                if stdin_is_pipe_or_socket() {
                    spawn_stdin_eof_watcher(Arc::downgrade(&session_start));
                }

                let weak_task = Arc::downgrade(&session_start);
                let result_block = make_recognition_block(move |res, err| {
                    if let Some(sess) = weak_task.upgrade() {
                        sess.handle_recognition_event(res, err);
                    }
                });
                // SAFETY: The single local request belongs to this session, and the block captures a weak session.
                let task = unsafe {
                    recognizer_start
                        .as_ref()
                        .recognitionTaskWithRequest_resultHandler(
                            state.request.0.as_ref(),
                            &result_block,
                        )
                };
                state.task = Some(SendRetained(task));
            });

            session
        }

        fn handle_recognition_event(
            self: &Arc<Self>,
            result: Option<(String, bool)>,
            error_desc: Option<String>,
        ) {
            let weak = Arc::downgrade(self);
            self.state_queue.exec_async(move || {
                let Some(sess) = weak.upgrade() else { return };
                let mut state = lock_unpoison(&sess.state);
                if state.finished {
                    return;
                }
                if let Some((raw_text, is_final)) = result {
                    let text = sanitize_single_line(&raw_text);
                    if is_final {
                        if !text.is_empty() {
                            write_stdout(&format!("FINAL: {text}\n"));
                            state.last_transcript = text;
                            state.emitted_final = true;
                        } else if !state.last_transcript.is_empty() && !state.emitted_final {
                            write_stdout(&format!("FINAL: {}\n", state.last_transcript));
                            state.emitted_final = true;
                        }
                        finish_and_exit_locked(&mut state, 0);
                    }
                    if !text.is_empty() && text != state.last_transcript {
                        write_stdout(&format!("PARTIAL: {text}\n"));
                        state.last_transcript = text;
                    }
                }
                if let Some(desc) = error_desc {
                    if state.stop_requested {
                        if !state.last_transcript.is_empty() && !state.emitted_final {
                            write_stdout(&format!("FINAL: {}\n", state.last_transcript));
                            state.emitted_final = true;
                        }
                        finish_and_exit_locked(&mut state, 0);
                    }
                    write_stderr(&format!("On-device dictation stopped unexpectedly: {desc}"));
                    finish_and_exit_locked(&mut state, 1);
                }
            });
        }

        fn request_clean_stop_async(self: &Arc<Self>) {
            let weak = Arc::downgrade(self);
            self.state_queue.exec_async(move || {
                if let Some(sess) = weak.upgrade() {
                    sess.request_clean_stop_on_queue();
                }
            });
        }

        fn request_clean_stop_on_queue(self: &Arc<Self>) {
            {
                let mut state = lock_unpoison(&self.state);
                if state.stop_requested || state.finished {
                    return;
                }
                state.stop_requested = true;
                cleanup_audio_locked(&mut state);
                // SAFETY: Audio capture has stopped and its tap was removed on this queue.
                unsafe { state.request.0.endAudio() };
            }

            let weak = Arc::downgrade(self);
            let deadline = DispatchTime::NOW.time(CLEAN_STOP_GRACE_NS);
            let _ = self.state_queue.after(deadline, move || {
                let Some(sess) = weak.upgrade() else { return };
                let mut state = lock_unpoison(&sess.state);
                if state.finished {
                    return;
                }
                if !state.last_transcript.is_empty() && !state.emitted_final {
                    write_stdout(&format!("FINAL: {}\n", state.last_transcript));
                    state.emitted_final = true;
                }
                finish_and_exit_locked(&mut state, 0);
            });
        }

        fn abort_with_error(self: &Arc<Self>, message: &'static str) {
            let weak = Arc::downgrade(self);
            self.state_queue.exec_async(move || {
                let Some(sess) = weak.upgrade() else { return };
                let mut state = lock_unpoison(&sess.state);
                if state.finished {
                    return;
                }
                write_stderr(message);
                finish_and_exit_locked(&mut state, 1);
            });
        }
    }

    fn start_audio_capture(
        request: &Retained<SFSpeechAudioBufferRecognitionRequest>,
    ) -> Retained<AVAudioEngine> {
        // SAFETY: Permission was granted. Inspect bus zero on a new, stopped engine.
        let (engine, input_node, input_format) = unsafe {
            let engine = AVAudioEngine::new();
            let input = engine.inputNode();
            let format = input.outputFormatForBus(0);
            if !(format.sampleRate() > 0.0 && format.channelCount() > 0) {
                fail_and_exit(
                    "No active microphone input was found on this Mac. Check System Settings > Sound.",
                    4,
                );
            }
            (engine, input, format)
        };

        let tap_request = SendRetained(request.clone());
        let tap_block = RcBlock::new(
            move |buffer: NonNull<AVAudioPCMBuffer>, _when: NonNull<AVAudioTime>| {
                autoreleasepool(|_| {
                    // SAFETY: The buffer is live for this callback. The tap retains its request.
                    unsafe { tap_request.as_ref().appendAudioPCMBuffer(buffer.as_ref()) };
                });
            },
        );
        // SAFETY: The engine is new and has no tap. AVFAudio copies the block
        // and retains it until we remove the tap on startup failure or shutdown.
        unsafe {
            input_node.installTapOnBus_bufferSize_format_block(
                0,
                TAP_BUFFER_FRAMES,
                Some(&input_format),
                RcBlock::as_ptr(&tap_block),
            );
            engine.prepare();
            if let Err(err) = engine.startAndReturnError() {
                input_node.removeTapOnBus(0);
                fail_and_exit(
                    &format!(
                        "Could not start the microphone on this Mac: {}",
                        err.localizedDescription()
                    ),
                    4,
                );
            }
        }
        engine
    }

    fn install_config_observer(
        engine: &AVAudioEngine,
        weak_session: Weak<LiveStreamSession>,
    ) -> SendRetained<ProtocolObject<dyn NSObjectProtocol>> {
        let block: RcBlock<dyn Fn(NonNull<NSNotification>)> =
            RcBlock::new(move |_notification: NonNull<NSNotification>| {
                if let Some(sess) = weak_session.upgrade() {
                    sess.abort_with_error(
                        "Audio input device changed while dictating. \
                         Restart dictation to continue.",
                    );
                }
            });
        // SAFETY: `AVAudioEngineConfigurationChangeNotification` is an immutable
        // constant exported by `AVFAudio.framework` for the process lifetime.
        let name = unsafe { AVAudioEngineConfigurationChangeNotification };
        let engine_obj: &AnyObject = engine.as_ref();
        // SAFETY: `engine_obj` is our live `AVAudioEngine`, `queue` is `None` (posting
        // thread), and `block` is `'static` and thread-safe (only upgrades a `Weak`
        // and dispatches async to `state_queue` without dropping the engine inline).
        let observer = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(name),
                Some(engine_obj),
                None,
                &block,
            )
        };
        SendRetained(observer)
    }

    fn spawn_stdin_eof_watcher(weak_session: Weak<LiveStreamSession>) {
        let utility_queue = DispatchQueue::global_queue(GlobalQueueIdentifier::QualityOfService(
            DispatchQoS::Utility,
        ));
        utility_queue.exec_async(move || {
            let mut buf = [0u8; 64];
            let mut stdin = io::stdin();
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) => break,
                    Ok(_) => continue,
                    Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            if let Some(sess) = weak_session.upgrade() {
                sess.request_clean_stop_async();
            }
        });
    }

    fn cleanup_audio_locked(state: &mut LiveState) {
        if let Some(observer) = state.config_observer.take() {
            let observer_obj: &AnyObject = observer.0.as_ref();
            // SAFETY: `observer_obj` is the opaque observer token returned by
            // `NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock`.
            unsafe { NSNotificationCenter::defaultCenter().removeObserver(observer_obj) };
        }
        // SAFETY: Cleanup runs on the session queue for the engine and tap we installed.
        unsafe {
            state.engine.0.inputNode().removeTapOnBus(0);
            if state.engine.0.isRunning() {
                state.engine.0.stop();
            }
        }
    }

    fn finish_and_exit_locked(state: &mut LiveState, code: i32) -> ! {
        state.finished = true;
        if !state.stop_requested {
            cleanup_audio_locked(state);
        }
        if let Some(task) = state.task.take() {
            // SAFETY: The task is owned by this session and cancelled on its serial queue.
            unsafe { task.0.cancel() };
        }
        if let Some(source) = state.term_source.take() {
            source.cancel();
        }
        if let Some(source) = state.int_source.take() {
            source.cancel();
        }
        std::process::exit(code);
    }

    // --- Local WAV transcription (`--wav <path>`) ---

    struct WavState {
        done: bool,
        best: String,
        task: Option<SendRetained<SFSpeechRecognitionTask>>,
        term_source: Option<DispatchRetained<DispatchSource>>,
        int_source: Option<DispatchRetained<DispatchSource>>,
    }

    struct WavSession {
        state_queue: DispatchRetained<DispatchQueue>,
        state: Mutex<WavState>,
    }

    impl WavSession {
        fn cancel_on_signal(&self) {
            let mut state = lock_unpoison(&self.state);
            if state.done {
                return;
            }
            state.done = true;
            if let Some(task) = state.task.take() {
                // SAFETY: The task is owned by this session and cancelled on its serial queue.
                unsafe { task.0.cancel() };
            }
            cancel_wav_sources(&mut state);
            drop(state);
            std::process::exit(130);
        }

        fn handle_recognition_event(
            self: &Arc<Self>,
            result: Option<(String, bool)>,
            error_desc: Option<String>,
        ) {
            let weak = Arc::downgrade(self);
            self.state_queue.exec_async(move || {
                let Some(sess) = weak.upgrade() else { return };
                let mut state = lock_unpoison(&sess.state);
                if state.done {
                    return;
                }
                if let Some((raw_text, is_final)) = result {
                    let text = raw_text.trim().to_owned();
                    if !text.is_empty() {
                        state.best = text;
                    }
                    if is_final {
                        state.done = true;
                        let best = std::mem::take(&mut state.best);
                        cancel_wav_sources(&mut state);
                        drop(state);
                        if !best.is_empty() {
                            write_stdout(&format!("{best}\n"));
                            std::process::exit(0);
                        }
                        fail_and_exit("No speech was detected in this WAV recording.", 1);
                    }
                }
                if let Some(desc) = error_desc {
                    state.done = true;
                    let best = std::mem::take(&mut state.best);
                    cancel_wav_sources(&mut state);
                    drop(state);
                    if !best.is_empty() {
                        write_stdout(&format!("{best}\n"));
                        std::process::exit(0);
                    }
                    fail_and_exit(&format!("On-device WAV transcription failed: {desc}"), 1);
                }
            });
        }
    }

    fn cancel_wav_sources(state: &mut WavState) {
        if let Some(source) = state.term_source.take() {
            source.cancel();
        }
        if let Some(source) = state.int_source.take() {
            source.cancel();
        }
    }

    fn transcribe_wav_file(path_os: &OsStr, interactive: bool) -> ! {
        let display_path = path_os.to_string_lossy();
        let exists_non_dir = std::fs::metadata(Path::new(path_os)).is_ok_and(|m| !m.is_dir());
        if !exists_non_dir {
            fail_and_exit(&format!("WAV file was not found: {display_path}"), 5);
        }
        let Some(path_str) = path_os.to_str() else {
            fail_and_exit(&format!("WAV file was not found: {display_path}"), 5);
        };
        let url = NSURL::fileURLWithPath(&NSString::from_str(path_str));

        ensure_speech_authorized(interactive);
        let recognizer = make_on_device_recognizer();
        // SAFETY: A local file URL for a fresh, authorized speech request.
        let request = unsafe {
            SFSpeechURLRecognitionRequest::initWithURL(SFSpeechURLRecognitionRequest::alloc(), &url)
        };
        configure_request(&request, false);

        let state_queue =
            DispatchQueue::new("sh.regents.cloak.dictate.wav", DispatchQueueAttr::SERIAL);
        let session = Arc::new(WavSession {
            state_queue,
            state: Mutex::new(WavState {
                done: false,
                best: String::new(),
                task: None,
                term_source: None,
                int_source: None,
            }),
        });

        let session_start = Arc::clone(&session);
        let recognizer_start = SendRetained(recognizer.clone());
        let request_start = SendRetained(request);
        session.state_queue.exec_sync(move || {
            let mut state = lock_unpoison(&session_start.state);
            let weak_sig = Arc::downgrade(&session_start);
            let (term, intr) = install_signal_pair(&session_start.state_queue, move || {
                if let Some(sess) = weak_sig.upgrade() {
                    sess.cancel_on_signal();
                }
            });
            state.term_source = Some(term);
            state.int_source = Some(intr);

            let weak_task = Arc::downgrade(&session_start);
            let result_block = make_recognition_block(move |res, err| {
                if let Some(sess) = weak_task.upgrade() {
                    sess.handle_recognition_event(res, err);
                }
            });
            // SAFETY: The single local request belongs to this session, and the block captures a weak session.
            let task = unsafe {
                recognizer_start
                    .as_ref()
                    .recognitionTaskWithRequest_resultHandler(request_start.as_ref(), &result_block)
            };
            state.task = Some(SendRetained(task));
        });

        NSRunLoop::mainRunLoop().run();
        drop((recognizer, session));
        std::process::exit(0);
    }

    // --- CLI entrypoints ---

    fn run_stream() -> ! {
        ensure_speech_authorized(true);
        ensure_microphone_authorized();
        let recognizer = make_on_device_recognizer();
        let session = LiveStreamSession::start(&recognizer);
        NSRunLoop::mainRunLoop().run();
        drop((recognizer, session));
        std::process::exit(0);
    }

    fn print_usage() {
        write_stdout(concat!(
            "cloak-dictate — Regents Cloak on-device macOS speech helper (zero cloud audio)\n",
            "Usage:\n",
            "  cloak-dictate --stream       Stream live mic on-device (PARTIAL:/FINAL: lines)\n",
            "  cloak-dictate --wav <path>   Transcribe local PCM WAV file on-device\n",
            "  cloak-dictate --wav-if-authorized <path>   Transcribe without prompting for access\n",
            "  cloak-dictate --version      Print helper version\n",
        ));
    }

    pub(super) fn run() {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        if args.is_empty()
            || args
                .iter()
                .any(|a| a.as_os_str() == OsStr::new("--help") || a.as_os_str() == OsStr::new("-h"))
        {
            print_usage();
            std::process::exit(0);
        }
        if args
            .iter()
            .any(|a| a.as_os_str() == OsStr::new("--version"))
        {
            write_stdout("cloak-dictate 0.1.0 (macOS on-device Apple Speech)\n");
            std::process::exit(0);
        }
        if args[0].as_os_str() == OsStr::new("--stream") {
            run_stream();
        }
        let interactive = args[0] == "--wav";
        if interactive || args[0] == "--wav-if-authorized" {
            if args.len() < 2 || args[1].is_empty() {
                fail_and_exit("Missing WAV file path after --wav.", 64);
            }
            transcribe_wav_file(args[1].as_os_str(), interactive);
        }
        fail_and_exit(
            &format!(
                "Unknown argument '{}'. Use --stream, --wav <path>, or --help.",
                args[0].to_string_lossy()
            ),
            64,
        );
    }
}
