import type { AppStateSnapshot } from "../types/cloak";

export type CloakPlatform = AppStateSnapshot["platform"];

const META: Record<CloakPlatform, {
  label: string; device: string; account: string; backing: string; tray: string;
  vmName: string; vmIsolation: string; disk: string; samplePath: string;
}> = {
  linux: { label: "Linux", device: "computer", account: "your Linux keyring", backing: "Linux Secret Service", tray: "Linux system tray", vmName: "Sealed KVM MicroVM", vmIsolation: "NIC-less KVM microVM (virtio-vsock)", disk: "Sealed LUKS2 payment-disk.img", samplePath: "/home/dev/repos/vault/config.ts" },
  macos: { label: "macOS", device: "Mac", account: "your Mac keychain", backing: "macOS Keychain", tray: "macOS menu bar", vmName: "Sealed Linux MicroVM", vmIsolation: "NIC-less Linux microVM (Virtualization.framework)", disk: "Sealed LUKS2 payment-disk.img", samplePath: "/Users/dev/repos/vault/config.ts" },
  windows: { label: "Windows", device: "PC", account: "your Windows account", backing: "Windows DPAPI", tray: "Windows system tray", vmName: "Sealed Hyper-V MicroVM", vmIsolation: "NIC-less Hyper-V microVM (AF_HYPERV)", disk: "Sealed LUKS2 payment-disk.vhdx", samplePath: "C:\\Users\\dev\\repos\\vault\\config.ts" },
};

export const platformLabel = (p: CloakPlatform) => META[p].label;
export const deviceNoun = (p: CloakPlatform) => META[p].device;
export const secretAccountLabel = (p: CloakPlatform) => META[p].account;
export const secretBackingName = (p: CloakPlatform) => META[p].backing;
export const systemTrayLabel = (p: CloakPlatform) => META[p].tray;
export const updatesHeading = (p: CloakPlatform) => `${META[p].label} updates`;
export const updatesCheckingLabel = (p: CloakPlatform) => `Checking for a ${META[p].label} update…`;
export const sealedVmName = (p: CloakPlatform) => META[p].vmName;
export const sealedVmIsolationDetail = (p: CloakPlatform) => META[p].vmIsolation;
export const sealedVmPaymentDiskLabel = (p: CloakPlatform) => META[p].disk;
export const supportsWsl2 = (p: CloakPlatform) => p === "windows";
export const sampleLocalPath = (p: CloakPlatform) => META[p].samplePath;
