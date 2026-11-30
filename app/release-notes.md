Cloak v0.5.1 (Beta) is a focused UI and state polish release addressing visual, alignment, and model-selection issues caught in a full screen-by-screen visual QA pass of v0.5.0.

What's fixed in v0.5.1:
- Consistent Default Local Model: Aligned Chat's titlebar pill, Local onboarding card, and Welcome Tour with Settings → Local Models (`MacHardwareProfile.localModelGuidance.recommendedBuiltInID`), so 16 GB+ Macs consistently recommend `Inkling 2 Mini (Fast)` instead of jumping to `Qwen 3.8 27B (Coding + Vision)` on 36–48 GB Macs.
- Menu Bar Panel Top-Edge Clamping: Clamped `MenuPanel` vertical positioning and dynamic height updates against the visible screen top edge so the panel never clips above the menu bar when the status item is overflowed.
- Cleaner `Run on` Popover: Excluded the `Qwen 3.5 9B` prompt rewriter from Local chat selection, focused the `This Mac` section on role-recommended and installed/selected models, and increased popover max height so all Cloud providers (`NEAR`, `Venice`, `Boundless`, `zkAPI`) and footer links stay cleanly visible without mid-row clipping.
- Dynamic Version in Beta Wallet Notice: Replaced the stale hardcoded `Cloak v0.2` string in **Funds** and **Settings → Wallets** with the live bundle version (`Cloak v0.5.1`).
- Offline Data Slider Alignment: Added `.labelsHidden()` to macOS Form sliders on `Kiwix Library`, `DevDocs`, and `CourtListener Bulk Data` so tracks align full-width from `Min` to `Max`.
- Accurate Darkbloom Model Badge & Attachment Copy: Guarded `DarkbloomMode.isModelServing(_:)` on `isOn` so models no longer display a green `Serving` pill while Darkbloom is `Stopped`, and updated Local Mode attachment copy to reflect native local photo Q&A and audio/video transcription.

Beta & Wallet Security Notice: Cloak v0.5 is beta software and has not yet been independently audited. Keep wallet balances small, back up keys with `.cloakvault` or withdraw funds before wiping or switching Macs (keys never sync to iCloud), and note the 30-day protocol limit on untouched zkAPI deposits. Read the full Wallet Security & Recovery guide at regents.sh/docs/cloak/wallets.

Full changelog: github.com/regents-ai/cloak/releases · Feedback: regents.sh/patchbay/cloak · @regents_sh on X
