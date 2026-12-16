// SPDX-FileCopyrightText: 2026 Swift Raccoon
// SPDX-License-Identifier: GPL-2.0-or-later OR GPL-3.0-or-later

import Foundation
import XCTest
@testable import Azimuth

final class RadioBackupTests: XCTestCase {
    func testOfflineReviewGroupsSharedChannelsAndRequiresSDHeader() throws {
        let directory = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: directory) }

        // Three regular memories in the first data page. Empty flags occupy
        // the rest of the image and the two matching slots have distinct names.
        var image = Data(repeating: 0, count: 500_480)
        image.replaceSubrange(0x200C..<0x2FA0, with: Data(repeating: 0xFF, count: 4 * 997))
        for (index, frequency) in [UInt32(145_240_000), 145_245_000, 145_240_000].enumerated() {
            let offset = 0x4000 + 40 * index
            withUnsafeBytes(of: frequency.littleEndian) { bytes in
                image.replaceSubrange(offset..<(offset + 4), with: bytes)
            }
        }
        image.replaceSubrange(0x10000..<0x10010, with: "Hill            ".utf8)
        image.replaceSubrange(0x10020..<0x10030, with: "Ridge           ".utf8)
        let raw = directory.appending(path: "backup.bin")
        try image.write(to: raw)
        let result = try RadioBackup.open(raw)
        XCTAssertEqual(result.channels.map(\.id), [0, 1, 2])
        XCTAssertEqual(result.matching("145.24", sharedOnly: true).map(\.id), [0, 2])
        XCTAssertEqual(result.matching("ridge", sharedOnly: true).map(\.id), [2])
        XCTAssertEqual(result.matching("001", sharedOnly: false).map(\.id), [1])
        XCTAssertEqual(try Data(contentsOf: raw), image)

        let configuration = directory.appending(path: "backup.D75")
        try image.write(to: configuration)
        XCTAssertThrowsError(try RadioBackup.open(configuration))
        var header = Data("Data For TH-D75".utf8)
        header.append(Data(repeating: 0, count: 256 - header.count))
        let full = header + image
        try full.write(to: configuration)
        XCTAssertEqual(try RadioBackup.open(configuration).channels.count, 3)
        try (full + Data([0])).write(to: configuration)
        XCTAssertThrowsError(try RadioBackup.open(configuration))
    }
}
