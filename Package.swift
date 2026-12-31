// swift-tools-version: 6.2
import PackageDescription

let package = Package(
    name: "hoshikuzu",
    platforms: [.iOS(.v18)],
    products: [
        .library(name: "Hoshikuzu", targets: ["Hoshikuzu"]),
    ],
    targets: [
        .binaryTarget(
            name: "Hoshikuzu",
            url: "https://github.com/Manhhao/hoshikuzu/releases/download/0.1.0/Hoshikuzu.xcframework.zip",
            checksum: "89554e051a909a2d10d8f241f08a356701255ae52db61951f377476a231fefd3"
        ),
    ]
)
