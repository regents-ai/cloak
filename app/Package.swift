// swift-tools-version: 6.2
import PackageDescription
import Foundation

let workspaceAgent = ProcessInfo.processInfo.environment["CLOAK_WORKSPACE_AGENT"] == "1"
let cloakFFIProfile = ProcessInfo.processInfo.environment["CLOAK_FFI_PROFILE"] ?? "debug"
let cloakFFILibDir = URL(fileURLWithPath: #filePath)
    .deletingLastPathComponent()
    .deletingLastPathComponent()
    .appendingPathComponent("core/target/\(cloakFFIProfile)")
    .path

let package = Package(
    name: "RegentsCloak",
    platforms: [.macOS("26.0")],
    dependencies: [
        .package(path: "../host"),
        .package(url: "https://github.com/apple/swift-argument-parser", exact: "1.8.2"),
        .package(url: "https://github.com/sparkle-project/Sparkle", exact: "2.8.1"),
        .package(url: "https://github.com/newmean-ai/pii", revision: "6e0d1376dbced7f1173eadd1cda3cbdeb5468a46"),
        .package(url: "https://github.com/FluidInference/FluidAudio", exact: "0.18.5", traits: ["TTS"]),
    ] + (workspaceAgent ? [
        .package(url: "https://github.com/nanocodexyz/nanocode-swift.git", revision: "1e5768ca3a56415b0f4c0a9b8091c89deab56b1e")
    ] : []),
    targets: [
        .target(name: "CCloakFFI", publicHeadersPath: "include"),
        .target(
            name: "CloakFFI",
            dependencies: ["CCloakFFI"],
            linkerSettings: [
                .unsafeFlags(["-L\(cloakFFILibDir)", "-lcloak_ffi"]),
                .linkedFramework("Security"),
                .linkedFramework("SystemConfiguration"),
                .linkedLibrary("iconv"),
            ]),
        .target(name: "CloakControl", dependencies: ["CloakFFI"]),
        .target(
            name: "CloakSupervisor",
            dependencies: ["CloakFFI", "CloakControl", .product(name: "CloakHost", package: "host")]),
        .target(
            name: "CloakChat",
            dependencies: ["CloakFFI", "CloakControl", .product(name: "CloakHost", package: "host")],
            linkerSettings: [.linkedLibrary("sqlite3")]),
        .target(name: "CloakDarkbloom"),
        .target(name: "CloakAntseed"),
        .target(
            name: "CloakDoor",
            dependencies: [
                "CloakFFI", "CloakControl", "CloakSupervisor", "CloakChat",
                .product(name: "NewmeanPII", package: "pii"),
            ]),
        .executableTarget(
            name: "RegentsCloak",
            dependencies: [
                "CloakFFI", "CloakControl", "CloakSupervisor", "CloakChat", "CloakDarkbloom", "CloakAntseed", "CloakDoor",
                .product(name: "FluidAudio", package: "FluidAudio"),
                .product(name: "Sparkle", package: "Sparkle"),
            ]),
        .executableTarget(
            name: "CloakWidgets",
            dependencies: ["CloakControl"]),
        .executableTarget(
            name: "cloak",
            dependencies: [
                "CloakFFI",
                "CloakControl",
                "CloakDoor",
                .product(name: "ArgumentParser", package: "swift-argument-parser"),
            ]),
        .testTarget(
            name: "CloakTests",
            dependencies: [
                "CloakFFI", "CloakChat", "CloakDarkbloom", "CloakAntseed", "CloakDoor", "CloakSupervisor",
                .product(name: "CloakHost", package: "host"),
                .product(name: "NewmeanPII", package: "pii"),
            ]),
    ] + (workspaceAgent ? [
        .executableTarget(
            name: "cloak-workspace-agent",
            dependencies: [.product(name: "Nanocode", package: "nanocode-swift")]),
        .executableTarget(
            name: "PhoneScreenshotQualification",
            dependencies: ["CloakChat"]),
        .executableTarget(
            name: "WorkspaceAgentQualification",
            dependencies: ["CloakDoor", "CloakSupervisor"]),
    ] : [])
)
