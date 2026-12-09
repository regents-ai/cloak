import type { AppStateSnapshot } from "../types/cloak";

export type CloakPlatform = AppStateSnapshot["platform"];
const META: Record<CloakPlatform, readonly [string, string, string, string, string, string, string, string, string]> = {
  linux: ["Linux", "computer", "your Linux keyring", "Linux Secret Service", "Linux system tray", "Sealed KVM MicroVM", "NIC-less KVM microVM (virtio-vsock)", "Sealed LUKS2 payment-disk.img", "/home/dev/repos/vault/config.ts"],
  macos: ["macOS", "Mac", "your Mac keychain", "macOS Keychain", "macOS menu bar", "Sealed Linux MicroVM", "NIC-less Linux microVM (Virtualization.framework)", "Sealed LUKS2 payment-disk.img", "/Users/dev/repos/vault/config.ts"],
  windows: ["Windows", "PC", "your Windows account", "Windows DPAPI", "Windows system tray", "Sealed Hyper-V MicroVM", "NIC-less Hyper-V microVM (AF_HYPERV)", "Sealed LUKS2 payment-disk.vhdx", "C:\\Users\\dev\\repos\\vault\\config.ts"],
};
const pick = (i: number) => (p: CloakPlatform) => META[p][i];
export const [platformLabel, deviceNoun, secretAccountLabel, secretBackingName, systemTrayLabel, sealedVmName, sealedVmIsolationDetail, sealedVmPaymentDiskLabel, sampleLocalPath] =
  [0, 1, 2, 3, 4, 5, 6, 7, 8].map(pick);
export const updatesHeading = (p: CloakPlatform) => `${META[p][0]} updates`;
export const updatesCheckingLabel = (p: CloakPlatform) => `Checking for a ${META[p][0]} update…`;
export const supportsWsl2 = (p: CloakPlatform) => p === "windows";
export const fileManagerLabel = (p: CloakPlatform) => (p === "windows" ? "File Explorer" : p === "macos" ? "Finder" : "File Manager");
