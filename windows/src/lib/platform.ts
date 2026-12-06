import type { AppStateSnapshot } from "../types/cloak";

export type CloakPlatform = AppStateSnapshot["platform"];

export function platformLabel(platform: CloakPlatform): string {
  switch (platform) {
    case "linux":
      return "Linux";
    case "macos":
      return "macOS";
    case "windows":
      return "Windows";
  }
}

export function deviceNoun(platform: CloakPlatform): string {
  switch (platform) {
    case "linux":
      return "computer";
    case "macos":
      return "Mac";
    case "windows":
      return "PC";
  }
}

export function secretAccountLabel(platform: CloakPlatform): string {
  switch (platform) {
    case "linux":
      return "your Linux keyring";
    case "macos":
      return "your Mac keychain";
    case "windows":
      return "your Windows account";
  }
}

export function secretBackingName(platform: CloakPlatform): string {
  switch (platform) {
    case "linux":
      return "Linux Secret Service";
    case "macos":
      return "macOS Keychain";
    case "windows":
      return "Windows DPAPI";
  }
}

export function systemTrayLabel(platform: CloakPlatform): string {
  switch (platform) {
    case "linux":
      return "Linux system tray";
    case "macos":
      return "macOS menu bar";
    case "windows":
      return "Windows system tray";
  }
}

export function updatesHeading(platform: CloakPlatform): string {
  switch (platform) {
    case "linux":
      return "Linux updates";
    case "macos":
      return "macOS updates";
    case "windows":
      return "Windows updates";
  }
}

export function updatesCheckingLabel(platform: CloakPlatform): string {
  switch (platform) {
    case "linux":
      return "Checking for a Linux update…";
    case "macos":
      return "Checking for a macOS update…";
    case "windows":
      return "Checking for a Windows update…";
  }
}

export function sealedVmName(platform: CloakPlatform): string {
  switch (platform) {
    case "linux":
      return "Sealed KVM MicroVM";
    case "macos":
      return "Sealed Linux MicroVM";
    case "windows":
      return "Sealed Hyper-V MicroVM";
  }
}

export function sealedVmIsolationDetail(platform: CloakPlatform): string {
  switch (platform) {
    case "linux":
      return "NIC-less KVM microVM (virtio-vsock)";
    case "macos":
      return "NIC-less Linux microVM (Virtualization.framework)";
    case "windows":
      return "NIC-less Hyper-V microVM (AF_HYPERV)";
  }
}

export function sealedVmPaymentDiskLabel(platform: CloakPlatform): string {
  switch (platform) {
    case "linux":
    case "macos":
      return "Sealed LUKS2 payment-disk.img";
    case "windows":
      return "Sealed LUKS2 payment-disk.vhdx";
  }
}

export function supportsWsl2(platform: CloakPlatform): boolean {
  return platform === "windows";
}

export function sampleLocalPath(platform: CloakPlatform): string {
  switch (platform) {
    case "linux":
      return "/home/dev/repos/vault/config.ts";
    case "macos":
      return "/Users/dev/repos/vault/config.ts";
    case "windows":
      return "C:\\Users\\dev\\repos\\vault\\config.ts";
  }
}
