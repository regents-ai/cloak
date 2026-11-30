// swift-tools-version: 6.0
import Foundation
import PackageDescription

let here = URL(filePath: #filePath).deletingLastPathComponent()
// App Sandbox requires a bundle identifier embedded in the helper binary.
let infoPlist = here.appending(path: "Info.plist").path

let package = Package(
    name: "cloak-worker-nano",
    platforms: [.macOS(.v15)],
    products: [
        .library(name: "NanoWorkerCore", targets: ["NanoWorkerCore"]),
        .executable(name: "cloak-worker-nano", targets: ["cloak-worker-nano"]),
    ],
    dependencies: [
        .package(path: "../rewriter-kit"),
    ],
    targets: [
        .target(
            name: "NanoWorkerCore",
            dependencies: [
                .product(name: "RewriterKit", package: "rewriter-kit"),
            ]
        ),
        .executableTarget(
            name: "cloak-worker-nano",
            dependencies: [
                "NanoWorkerCore",
                .product(name: "RewriterKit", package: "rewriter-kit"),
            ],
            linkerSettings: [
                .unsafeFlags([
                    "-Xlinker", "-sectcreate", "-Xlinker", "__TEXT", "-Xlinker", "__info_plist", "-Xlinker", infoPlist,
                ])
            ]
        ),
        .testTarget(
            name: "NanoWorkerTests",
            dependencies: [
                "NanoWorkerCore",
                .product(name: "RewriterKit", package: "rewriter-kit"),
            ]
        ),
    ]
)
