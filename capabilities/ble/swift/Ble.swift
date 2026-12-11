import CoreBluetooth
import Foundation
import os

// The generic Bluetooth layer on iOS: the GATT server (`BleGattServer`),
// the GATT client and the scan window (`BleGattClient`), advertising a
// service with 16-bit service UUIDs (`BleAdvertiser`), the sighting scan
// (`BleSighting`) and the Bluetooth-state watch (`AmbossBleState`). Rust
// calls the `amboss_ble_*` entries below (`apple.rs`); what the radio
// observed goes up through the `amboss_ble_report_*` up-calls (into the
// platform event registry) and the `amboss_ble_on_*` up-calls (the app's events)
// Rust implements. What the 16-bit UUIDs and the characteristics mean is
// the app's.

let bleLockQueue = DispatchQueue(label: "amboss.ble.lock")
let bleQueue = DispatchQueue(label: "amboss.ble.queue")
private var bleAdvertiser: BleAdvertiser?
private var bleSighting: BleSighting?
private var bleServer: BleGattServer?

/// `BleFailure`'s codes (`codes.rs`): the typed failures Rust tells apart.
enum BleFailureCode {
    static let notSupported: Int32 = 0
    static let poweredOff: Int32 = 1
    static let permissionDenied: Int32 = 2
    static let timeout: Int32 = 3
    static let linkDropped: Int32 = 4
    static let notFound: Int32 = 5
    static let refused: Int32 = 6
    /// A peer's ATT status `n` crosses as this plus `n`.
    static let statusBase: Int32 = 256
}

/// The failure a Bluetooth state means; nil while the radio is still
/// starting (`.unknown`, `.resetting`).
func bleStateFailure(_ state: CBManagerState) -> BleStartFailure? {
    switch state {
    case .poweredOn, .unknown, .resetting:
        return nil
    case .poweredOff:
        return BleStartFailure(code: BleFailureCode.poweredOff, message: "Bluetooth powered off")
    case .unsupported:
        return BleStartFailure(code: BleFailureCode.notSupported, message: "Bluetooth not supported")
    case .unauthorized:
        return BleStartFailure(
            code: BleFailureCode.permissionDenied, message: "Bluetooth permission denied")
    @unknown default:
        return BleStartFailure(code: BleFailureCode.refused, message: "Bluetooth state unknown")
    }
}

/// What a CoreBluetooth error means: a peer's ATT status typed, anything
/// else a refusal.
func bleErrorFailure(_ error: Error, _ what: String) -> BleStartFailure {
    let nsError = error as NSError
    if nsError.domain == CBATTErrorDomain, (0...255).contains(nsError.code) {
        return BleStartFailure(
            code: BleFailureCode.statusBase + Int32(nsError.code),
            message: "\(what): ATT status \(nsError.code) (\(error.localizedDescription))")
    }
    return BleStartFailure(code: BleFailureCode.refused, message: "\(what): \(error.localizedDescription)")
}

/// The peripherals a scan saw, by identifier: CoreBluetooth hands a
/// connect only an object it gave out, so the scans keep them for the
/// client (`BleGattClient.connect`).
enum BlePeripherals {
    private static var known: [UUID: CBPeripheral] = [:]

    static func note(_ peripheral: CBPeripheral) {
        bleLockQueue.sync { known[peripheral.identifier] = peripheral }
    }

    static func get(_ id: UUID) -> CBPeripheral? {
        bleLockQueue.sync { known[id] }
    }
}

/// The 16-bit value of a `CBUUID` that is one; nil for a 128-bit one.
func bleUuid16(_ uuid: CBUUID) -> UInt16? {
    let data = uuid.data
    return data.count == 2 ? (UInt16(data[0]) << 8) | UInt16(data[1]) : nil
}

/// A text as a C string for an up-call's duration.
func bleWithCString<R>(_ text: String, _ body: (UnsafePointer<CChar>) -> R) -> R {
    text.withCString(body)
}

/// A failure an entry answers with: its `BleFailureCode` and what happened.
struct BleStartFailure: Error {
    let code: Int32
    let message: String
}

/// NSLog's arguments show as `<private>` in the device log; these traces
/// carry no personal data, so they go out public.
func bleLog(_ message: String) {
    os_log("%{public}@", message)
}

// The up-calls into Rust (`apple.rs`): plain C arguments, no return value.
@_silgen_name("amboss_ble_report_seen")
func ambossBleReportSeen(
    _ address: UnsafePointer<CChar>, _ uuids16: UnsafePointer<UInt16>?, _ count: Int)

@_silgen_name("amboss_ble_report_bluetooth_back")
func ambossBleReportBluetoothBack()

// The app's events (`GattEvents`, `apple.rs`): the server's callbacks, a
// client link's pushes and drop, a scan window's advertisers. A
// characteristic is the index in the spec the server was opened / the link
// was connected with.
@_silgen_name("amboss_ble_on_connected")
func ambossBleOnConnected(_ link: UInt32)

@_silgen_name("amboss_ble_on_disconnected")
func ambossBleOnDisconnected(_ link: UInt32)

@_silgen_name("amboss_ble_on_mtu")
func ambossBleOnMtu(_ link: UInt32, _ mtu: UInt16)

@_silgen_name("amboss_ble_on_subscribe")
func ambossBleOnSubscribe(_ link: UInt32, _ characteristic: Int32, _ mode: Int32)

@_silgen_name("amboss_ble_on_write")
func ambossBleOnWrite(
    _ link: UInt32, _ characteristic: Int32, _ value: UnsafePointer<UInt8>?, _ length: Int)

@_silgen_name("amboss_ble_on_prepare")
func ambossBleOnPrepare(
    _ link: UInt32, _ characteristic: Int32, _ offset: UInt16, _ value: UnsafePointer<UInt8>?,
    _ length: Int)

@_silgen_name("amboss_ble_on_execute")
func ambossBleOnExecute(_ link: UInt32, _ commit: Bool)

/// Writes the read's answer into `out` (`capacity` bytes); its length, or
/// -1 for no answer.
@_silgen_name("amboss_ble_on_read")
func ambossBleOnRead(
    _ link: UInt32, _ characteristic: Int32, _ out: UnsafeMutablePointer<UInt8>, _ capacity: Int
) -> Int

/// Writes the push's next chunk into `out`; its length, or -1 when the push
/// ends.
@_silgen_name("amboss_ble_on_push_next")
func ambossBleOnPushNext(
    _ link: UInt32, _ characteristic: Int32, _ out: UnsafeMutablePointer<UInt8>, _ capacity: Int
) -> Int

@_silgen_name("amboss_ble_on_push_done")
func ambossBleOnPushDone(_ link: UInt32, _ characteristic: Int32, _ queued: Bool)

@_silgen_name("amboss_ble_on_bluetooth_down")
func ambossBleOnBluetoothDown()

@_silgen_name("amboss_ble_on_notified")
func ambossBleOnNotified(
    _ link: UInt32, _ characteristic: Int32, _ value: UnsafePointer<UInt8>?, _ length: Int)

@_silgen_name("amboss_ble_on_link_down")
func ambossBleOnLinkDown(_ link: UInt32)

@_silgen_name("amboss_ble_on_advert_seen")
func ambossBleOnAdvertSeen(
    _ address: UnsafePointer<CChar>, _ rssi: Int32, _ uuids16: UnsafePointer<UInt16>?, _ count: Int)

/// The largest attribute value (`MAX_ATT_VALUE`): what a read's or a push's
/// answer may hold.
let bleMaxAttValue = 517

// --- the GATT server ---

/// Serves `serviceId` with `count` characteristics — `uuids` newline-
/// separated, each one's `properties` (`CharacteristicProperties` bits) and
/// its fixed value (`values`, concatenated; `valueLengths[i]` is its length,
/// -1 for none) — in place of a server before; waits up to `timeoutMs` for
/// the service to be added.
@_cdecl("amboss_ble_open_server")
public func ambossBleOpenServer(
    serviceId: UnsafePointer<CChar>, uuids: UnsafePointer<CChar>, properties: UnsafePointer<UInt32>?,
    values: UnsafePointer<UInt8>?, valueLengths: UnsafePointer<Int64>?, count: Int,
    timeoutMs: UInt64, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let uuidTexts = String(cString: uuids).split(separator: "\n", omittingEmptySubsequences: false)
        .map(String.init)
    guard uuidTexts.count == count || (count == 0 && uuidTexts == [""]) else {
        return ambossFailWith(BleFailureCode.refused, "openServer: \(uuidTexts.count) UUIDs for \(count) characteristics", err)
    }
    var specs: [BleCharacteristicSpec] = []
    var cursor = 0
    for index in 0..<count {
        let bits = properties?[index] ?? 0
        let length = Int(valueLengths?[index] ?? -1)
        var value: Data? = nil
        if length >= 0 {
            value = values.map { Data(bytes: $0 + cursor, count: length) } ?? Data()
            cursor += length
        }
        specs.append(BleCharacteristicSpec(uuid: CBUUID(string: uuidTexts[index]), properties: bits, value: value))
    }
    let service = CBUUID(string: String(cString: serviceId))
    AmbossBleState.watch()
    return bleLockQueue.sync {
        if let existing = bleServer {
            existing.stop()
            bleServer = nil
        }
        let server = BleGattServer(serviceUUID: service, specs: specs, queue: bleQueue)
        if let failure = server.start(timeoutMs: timeoutMs) {
            return ambossFailWith(failure.code, failure.message, err)
        }
        bleServer = server
        return ambossAnswer(Data(), out, outLength, err)
    }
}

@_cdecl("amboss_ble_close_server")
public func ambossBleCloseServer(
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    return bleLockQueue.sync {
        bleServer?.stop()
        bleServer = nil
        return ambossAnswer(Data(), out, outLength, err)
    }
}

/// Starts (or resumes) the push of `characteristic` to `link`'s central.
@_cdecl("amboss_ble_kick_push")
public func ambossBleKickPush(link: UInt32, characteristic: Int32) {
    let server = bleLockQueue.sync { bleServer }
    server?.kickPush(link: link, characteristic: Int(characteristic))
}

// --- the GATT client ---

/// Connects to the peripheral `address` (its identifier), discovers
/// `serviceId` and which of the `count` newline-separated `uuids` it serves,
/// all within `timeoutMs`. Answers the link's id (u32), the MTU (u16), then
/// `count` present flags and `count` indicating flags, big-endian.
@_cdecl("amboss_ble_connect")
public func ambossBleConnect(
    address: UnsafePointer<CChar>, serviceId: UnsafePointer<CChar>, uuids: UnsafePointer<CChar>,
    count: Int, timeoutMs: UInt64, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    guard let id = UUID(uuidString: String(cString: address)) else {
        return ambossFailWith(BleFailureCode.notFound, "connect: `\(String(cString: address))` is no peripheral identifier", err)
    }
    let uuidTexts = count == 0
        ? []
        : String(cString: uuids).split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
    guard uuidTexts.count == count else {
        return ambossFailWith(BleFailureCode.refused, "connect: \(uuidTexts.count) UUIDs for \(count) characteristics", err)
    }
    AmbossBleState.watch()
    switch BleGattClient.shared.connect(
        id, service: CBUUID(string: String(cString: serviceId)),
        characteristics: uuidTexts.map { CBUUID(string: $0) }, timeoutMs: timeoutMs)
    {
    case .success(let facts):
        return ambossAnswer(facts, out, outLength, err)
    case .failure(let failure):
        return ambossFailWith(failure.code, failure.message, err)
    }
}

@_cdecl("amboss_ble_read")
public func ambossBleRead(
    link: UInt32, characteristic: Int32, timeoutMs: UInt64, out: AmbossOut,
    outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    switch BleGattClient.shared.read(link: link, characteristic: Int(characteristic), timeoutMs: timeoutMs) {
    case .success(let value):
        return ambossAnswer(value, out, outLength, err)
    case .failure(let failure):
        return ambossFailWith(failure.code, failure.message, err)
    }
}

@_cdecl("amboss_ble_write")
public func ambossBleWrite(
    link: UInt32, characteristic: Int32, value: UnsafePointer<UInt8>?, length: Int,
    withResponse: Bool, timeoutMs: UInt64, out: AmbossOut, outLength: AmbossOutLength,
    err: AmbossErr
) -> Int32 {
    let data = value.map { Data(bytes: $0, count: length) } ?? Data()
    if let failure = BleGattClient.shared.write(
        link: link, characteristic: Int(characteristic), value: data, withResponse: withResponse,
        timeoutMs: timeoutMs)
    {
        return ambossFailWith(failure.code, failure.message, err)
    }
    return ambossAnswer(Data(), out, outLength, err)
}

/// Answers the subscription's mode: 1 notifications, 2 indications.
@_cdecl("amboss_ble_subscribe")
public func ambossBleSubscribe(
    link: UInt32, characteristic: Int32, timeoutMs: UInt64, out: AmbossOut,
    outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    switch BleGattClient.shared.subscribe(link: link, characteristic: Int(characteristic), timeoutMs: timeoutMs) {
    case .success(let mode):
        return ambossAnswer(Data([mode]), out, outLength, err)
    case .failure(let failure):
        return ambossFailWith(failure.code, failure.message, err)
    }
}

@_cdecl("amboss_ble_disconnect")
public func ambossBleDisconnect(link: UInt32) {
    BleGattClient.shared.disconnect(link: link)
}

/// Scans for `serviceId` for `windowMs` — or until `graceMs` after the first
/// advertiser (0: the full window); every advertiser goes up as
/// `amboss_ble_on_advert_seen`. Blocks for the window.
@_cdecl("amboss_ble_scan_window")
public func ambossBleScanWindow(
    serviceId: UnsafePointer<CChar>, windowMs: UInt64, graceMs: UInt64, out: AmbossOut,
    outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    AmbossBleState.watch()
    if let failure = BleGattClient.shared.scanWindow(
        service: CBUUID(string: String(cString: serviceId)), windowMs: windowMs, graceMs: graceMs)
    {
        return ambossFailWith(failure.code, failure.message, err)
    }
    return ambossAnswer(Data(), out, outLength, err)
}

/// Advertises `serviceId` and the 16-bit service UUIDs `uuids16`, in order,
/// in place of an advertisement before; waits up to `timeoutMs` for it to
/// start.
@_cdecl("amboss_ble_start_advertising")
public func ambossBleStartAdvertising(
    serviceId: UnsafePointer<CChar>, uuids16: UnsafePointer<UInt16>?, count: Int,
    timeoutMs: UInt64, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let serviceString = String(cString: serviceId)
    let uuids = uuids16.map { Array(UnsafeBufferPointer(start: $0, count: count)) } ?? []
    AmbossBleState.watch()

    return bleLockQueue.sync {
        if let existing = bleAdvertiser {
            // Whether iOS still advertised before the restart is worth a
            // trace: a scanner may have lost this phone's advert.
            bleLog(
                "amboss.ble: advertising restarted (was on the air: \(existing.isAdvertising ? "yes" : "no"))"
            )
            existing.stop()
            bleAdvertiser = nil
        }
        let advertiser = BleAdvertiser(queue: bleQueue)
        if let failure = advertiser.start(
            serviceId: serviceString, uuids16: uuids, timeoutMs: timeoutMs)
        {
            return ambossFailWith(failure.code, failure.message, err)
        }
        bleAdvertiser = advertiser
        return ambossAnswer(Data(), out, outLength, err)
    }
}

@_cdecl("amboss_ble_stop_advertising")
public func ambossBleStopAdvertising(
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    return bleLockQueue.sync {
        if let advertiser = bleAdvertiser {
            advertiser.stop()
            bleAdvertiser = nil
        }
        return ambossAnswer(Data(), out, outLength, err)
    }
}

/// One continuous scan for `serviceId` (`BleSighting`); returns at once.
@_cdecl("amboss_ble_start_sighting")
public func ambossBleStartSighting(
    serviceId: UnsafePointer<CChar>, out: AmbossOut, outLength: AmbossOutLength,
    err: AmbossErr
) -> Int32 {
    let serviceUUID = CBUUID(string: String(cString: serviceId))
    AmbossBleState.watch()
    return bleLockQueue.sync {
        if bleSighting == nil {
            bleSighting = BleSighting(serviceUUID: serviceUUID, queue: bleQueue)
        }
        return ambossAnswer(Data(), out, outLength, err)
    }
}

@_cdecl("amboss_ble_stop_sighting")
public func ambossBleStopSighting(
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    return bleLockQueue.sync {
        bleSighting?.stop()
        bleSighting = nil
        return ambossAnswer(Data(), out, outLength, err)
    }
}
