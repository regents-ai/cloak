Cloak 0.6.5 Beta adds per-app private cloud switches to the Mac menu bar and fixes two problems that could make Cloak appear stuck.

- In Settings → Connected Apps, click **Pin** beside an app. Open the Cloak menu to switch that app between its saved private cloud provider and local inference. If the app has no cloud provider yet, choose one in the menu. Your other apps keep their settings.
- Tor now starts when a previously downloaded local-model engine differs from the current release. Cloak still verifies the files Tor needs and checks the model engine when you use it. The installer also gives other users of the same Mac access to the bundled Tor program.
- Fixed a Quit hang that could leave Cloak showing “Cloak is stopping” and prevent Pause or Resume from responding. Connect an App now shows the new key or an error, and you can cancel while it waits for Keychain access.

Beta & Wallet Security Notice: Cloak v0.6 is beta software and has not yet been independently audited. Keep wallet balances small, back up keys with `.cloakvault` or withdraw funds before wiping or switching Macs (keys never sync to iCloud), and note the 30-day protocol limit on untouched zkAPI deposits. Read the full Wallet Security & Recovery guide at regents.sh/docs/cloak/wallets.

Full changelog: github.com/regents-ai/cloak/releases · Feedback: regents.sh/patchbay/cloak · @regents_sh on X
