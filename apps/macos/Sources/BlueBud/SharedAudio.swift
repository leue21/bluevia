import AudioToolbox
import CoreAudio
import Foundation

struct AudioOutput: Equatable {
    let id: AudioDeviceID
    let uid: String
    let name: String

    var address: String {
        let value = uid.lowercased()
        return (value.hasSuffix(":output") ? String(value.dropLast(7)) : value)
            .replacingOccurrences(of: ":", with: "-")
    }

    /// Some audio output UIDs are opaque. Only pass actual addresses to IOBluetooth.
    var bluetoothAddress: String? {
        let fields = address.split(separator: "-", omittingEmptySubsequences: false)
        guard fields.count == 6, fields.allSatisfy({ $0.count == 2 && $0.allSatisfy(\.isHexDigit) }) else {
            return nil
        }
        return address
    }
}

protocol AudioRouting {
    func bluetoothOutputs() throws -> [AudioOutput]
    func current() throws -> AudioDeviceID
    func volume(_ id: AudioDeviceID) -> Float?
    func setVolume(_ level: Float, on id: AudioDeviceID) throws
    func activeMembers(of id: AudioDeviceID) throws -> Set<AudioDeviceID>
    func select(_ id: AudioDeviceID) throws
    func create(_ first: AudioOutput, _ second: AudioOutput) throws -> AudioDeviceID
    func destroy(_ id: AudioDeviceID) throws
}

struct SharedAudio {
    private let audio: AudioRouting
    private var session: (id: AudioDeviceID, previous: AudioDeviceID, pair: [AudioOutput])?
    private(set) var outputs: [AudioOutput] = []
    private(set) var routedAddresses: Set<String> = []

    private mutating func updateRoute(_ ids: Set<AudioDeviceID>) {
        routedAddresses = Set(outputs.filter { ids.contains($0.id) }.map(\.address))
    }

    private(set) var volumes: [String: Float] = [:]
    var active: Bool { session != nil }
    var sharing: Bool { active || routedAddresses.count > 1 }

    mutating func setVolume(_ level: Float, on output: AudioOutput) throws {
        guard outputs.contains(output), volumes[output.address] != nil,
              level.isFinite, (0...1).contains(level) else { throw AudioError.unavailable }
        try audio.setVolume(level, on: output.id)
        volumes[output.address] = level
    }

    mutating func select(_ output: AudioOutput) throws {
        guard try audio.bluetoothOutputs().contains(output) else { throw AudioError.unavailable }
        try audio.select(output.id)
        if let session {
            try audio.destroy(session.id)
            self.session = nil
        }
        updateRoute([output.id])
    }

    func hasSameContent(as other: SharedAudio) -> Bool {
        outputs == other.outputs && routedAddresses == other.routedAddresses
            && volumes == other.volumes && session?.id == other.session?.id
    }

    var pair: [AudioOutput] { session?.pair ?? outputs }

    init(audio: AudioRouting = MacAudio()) {
        self.audio = audio
    }

    mutating func refresh() throws {
        outputs = try audio.bluetoothOutputs()
        volumes.removeAll(keepingCapacity: true)
        for output in outputs { volumes[output.address] = audio.volume(output.id) }
        let current = try audio.current()
        if let session, current != session.id || !session.pair.allSatisfy(outputs.contains) {
            try endSession()
        } else {
            try readRoute(current)
        }
    }

    private mutating func readRoute(_ current: AudioDeviceID) throws {
        routedAddresses = []
        let members = try audio.activeMembers(of: current)
        updateRoute(members.union([current]))
    }

    mutating func start() throws {
        guard !sharing, outputs.count == 2,
              try audio.bluetoothOutputs() == outputs else {
            throw AudioError.unavailable
        }
        let previous = try audio.current()
        let id = try audio.create(outputs[0], outputs[1])
        session = (id, previous, outputs)
        do {
            try audio.select(id)
            updateRoute(Set(outputs.map(\.id)))
        } catch {
            try endSession()
            throw error
        }
    }

    mutating func stop(selectedAddress: String? = nil, preferredAddress: String? = nil) throws {
        guard sharing else { return }
        let originalPair = pair
        outputs = try audio.bluetoothOutputs()
        let available = originalPair.filter { outputs.contains($0) }
        let target = available.first { $0.id == session?.previous }
            ?? available.first { $0.address == selectedAddress?.lowercased() }
            ?? available.first { $0.address == preferredAddress }
            ?? available.first
        if active {
            try endSession(target: target?.id)
        } else {
            // External aggregates belong to the user. Only change the default route.
            try readRoute(audio.current())
            guard sharing, let target else { return }
            try select(target)
        }
    }

    mutating func endSession(target: AudioDeviceID? = nil) throws {
        guard let session else { return }
        routedAddresses = []
        do {
            if try audio.current() == session.id {
                try audio.select(target ?? session.previous)
            }
        } catch {
            try audio.destroy(session.id)
            self.session = nil
            throw error
        }
        try audio.destroy(session.id)
        self.session = nil
        try readRoute(audio.current())
    }
}

private enum AudioError: LocalizedError {
    case unavailable
    case status(OSStatus)

    var errorDescription: String? {
        switch self {
        case .unavailable: "Audio outputs changed. Refresh devices and try again."
        case .status(let code): "Couldn’t change shared audio (Core Audio \(code))."
        }
    }
}

private struct MacAudio: AudioRouting {
    private let system = AudioObjectID(kAudioObjectSystemObject)

    private func check(_ status: OSStatus) throws {
        if status != noErr { throw AudioError.status(status) }
    }

    private func address(_ selector: AudioObjectPropertySelector,
                         scope: AudioObjectPropertyScope = kAudioObjectPropertyScopeGlobal) -> AudioObjectPropertyAddress {
        AudioObjectPropertyAddress(mSelector: selector, mScope: scope, mElement: kAudioObjectPropertyElementMain)
    }

    private func number(_ id: AudioObjectID, _ selector: AudioObjectPropertySelector) throws -> UInt32 {
        var key = address(selector)
        var value: UInt32 = 0
        var size = UInt32(MemoryLayout.size(ofValue: value))
        try check(AudioObjectGetPropertyData(id, &key, 0, nil, &size, &value))
        return value
    }

    private func string(_ id: AudioObjectID, _ selector: AudioObjectPropertySelector) throws -> String {
        var key = address(selector)
        var value: Unmanaged<CFString>?
        var size = UInt32(MemoryLayout.size(ofValue: value))
        try check(AudioObjectGetPropertyData(id, &key, 0, nil, &size, &value))
        guard let value else { throw AudioError.unavailable }
        return value.takeRetainedValue() as String
    }

    func activeMembers(of id: AudioDeviceID) throws -> Set<AudioDeviceID> {
        var key = address(kAudioAggregateDevicePropertyActiveSubDeviceList)
        guard AudioObjectHasProperty(id, &key) else { return [] }
        return Set(try deviceIDs(id, key: key))
    }

    private func deviceIDs(_ id: AudioObjectID, key: AudioObjectPropertyAddress) throws -> [AudioDeviceID] {
        var key = key
        var size: UInt32 = 0
        try check(AudioObjectGetPropertyDataSize(id, &key, 0, nil, &size))
        guard size > 0 else { return [] }
        let stride = MemoryLayout<AudioDeviceID>.stride
        var ids = [AudioDeviceID](repeating: 0, count: Int(size) / stride)
        try check(AudioObjectGetPropertyData(id, &key, 0, nil, &size, &ids))
        return Array(ids.prefix(Int(size) / stride))
    }

    func bluetoothOutputs() throws -> [AudioOutput] {
        let ids = try deviceIDs(system, key: address(kAudioHardwarePropertyDevices))
        return try ids.compactMap { id in
            let transport = try number(id, kAudioDevicePropertyTransportType)
            guard transport == kAudioDeviceTransportTypeBluetooth || transport == kAudioDeviceTransportTypeBluetoothLE,
                  try number(id, kAudioDevicePropertyDeviceIsAlive) != 0 else { return nil }
            var streams = address(kAudioDevicePropertyStreams, scope: kAudioDevicePropertyScopeOutput)
            var bytes: UInt32 = 0
            try check(AudioObjectGetPropertyDataSize(id, &streams, 0, nil, &bytes))
            guard bytes > 0 else { return nil }
            return try AudioOutput(id: id, uid: string(id, kAudioDevicePropertyDeviceUID),
                                   name: string(id, kAudioObjectPropertyName))
        }.sorted { $0.uid < $1.uid }
    }

    private func volumeKey(_ id: AudioDeviceID) -> AudioObjectPropertyAddress? {
        for selector in [kAudioHardwareServiceDeviceProperty_VirtualMainVolume, kAudioDevicePropertyVolumeScalar] {
            var key = address(selector, scope: kAudioDevicePropertyScopeOutput)
            var writable = DarwinBoolean(false)
            if AudioObjectHasProperty(id, &key),
               AudioObjectIsPropertySettable(id, &key, &writable) == noErr, writable.boolValue {
                return key
            }
        }
        return nil
    }

    func volume(_ id: AudioDeviceID) -> Float? {
        guard var key = volumeKey(id) else { return nil }
        var value: Float = 0
        var size = UInt32(MemoryLayout<Float>.size)
        guard AudioObjectGetPropertyData(id, &key, 0, nil, &size, &value) == noErr,
              (0...1).contains(value) else { return nil }
        return value
    }

    func setVolume(_ level: Float, on id: AudioDeviceID) throws {
        guard var key = volumeKey(id) else { throw AudioError.unavailable }
        var value = level
        try check(AudioObjectSetPropertyData(id, &key, 0, nil, UInt32(MemoryLayout<Float>.size), &value))
    }

    func current() throws -> AudioDeviceID {
        try number(system, kAudioHardwarePropertyDefaultOutputDevice)
    }

    func select(_ id: AudioDeviceID) throws {
        var key = address(kAudioHardwarePropertyDefaultOutputDevice)
        var value = id
        try check(AudioObjectSetPropertyData(system, &key, 0, nil, UInt32(MemoryLayout.size(ofValue: value)), &value))
    }

    func create(_ first: AudioOutput, _ second: AudioOutput) throws -> AudioDeviceID {
        let configuration: [String: Any] = [
            kAudioAggregateDeviceNameKey: "BlueBud Shared Audio",
            kAudioAggregateDeviceUIDKey: "BlueBud-\(UUID().uuidString)",
            kAudioAggregateDeviceIsPrivateKey: 0,
            kAudioAggregateDeviceIsStackedKey: 1,
            kAudioAggregateDeviceMainSubDeviceKey: first.uid,
            kAudioAggregateDeviceSubDeviceListKey: [
                [kAudioSubDeviceUIDKey: first.uid],
                [kAudioSubDeviceUIDKey: second.uid, kAudioSubDeviceDriftCompensationKey: 1],
            ],
        ]
        var id: AudioDeviceID = 0
        try check(AudioHardwareCreateAggregateDevice(configuration as CFDictionary, &id))
        return id
    }

    func destroy(_ id: AudioDeviceID) throws {
        try check(AudioHardwareDestroyAggregateDevice(id))
    }
}
