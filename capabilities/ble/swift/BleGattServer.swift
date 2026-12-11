import CoreBluetooth
import Foundation

/// One characteristic of a served spec: its UUID, its properties
/// (`CharacteristicProperties` bits: READ 0x02, WRITE_WITHOUT_RESPONSE 0x04,
/// WRITE 0x08, NOTIFY 0x10, INDICATE 0x20) and its fixed value, if any.
struct BleCharacteristicSpec {
    let uuid: CBUUID
    let properties: UInt32
    let value: Data?

    var cbProperties: CBCharacteristicProperties {
        var result: CBCharacteristicProperties = []
        if properties & 0x02 != 0 { result.insert(.read) }
        if properties & 0x04 != 0 { result.insert(.writeWithoutResponse) }
        if properties & 0x08 != 0 { result.insert(.write) }
        if properties & 0x10 != 0 { result.insert(.notify) }
        if properties & 0x20 != 0 { result.insert(.indicate) }
        return result
    }

    var permissions: CBAttributePermissions {
        var result: CBAttributePermissions = []
        if properties & 0x02 != 0 { result.insert(.readable) }
        if properties & 0x0C != 0 { result.insert(.writeable) }
        return result
    }

    var indicates: Bool { properties & 0x20 != 0 }
}

/// The GATT server: serves one spec, every callback up to the app's events
/// (`amboss_ble_on_*`) at once, naming each central by a link id minted
/// when it is first heard from. CoreBluetooth tells a peripheral manager
/// nothing of a central's connection or its end: a central is connected
/// when its first write, read or subscription lands, and gone when it
/// unsubscribed from its last characteristic. A characteristic with a
/// fixed value is read by CoreBluetooth itself.
///
/// Pushes: `kickPush` starts the push of a characteristic to a central;
/// chunks come from `amboss_ble_on_push_next` while the stack takes them;
/// a chunk the stack refused waits for `peripheralManagerIsReady`. The
/// stack confirms nothing per chunk, so each is reported queued.
final class BleGattServer: NSObject, CBPeripheralManagerDelegate {
    private struct PushKey: Hashable {
        let link: UInt32
        let characteristic: Int
    }

    private let serviceUUID: CBUUID
    private let specs: [BleCharacteristicSpec]
    private let queue: DispatchQueue
    private var peripheral: CBPeripheralManager?
    private var service: CBMutableService?
    private var characteristics: [CBMutableCharacteristic] = []
    private var startSemaphore: DispatchSemaphore?
    private var startFailure: BleStartFailure?
    private var started = false
    /// The link id of each central heard from, and the central of each id.
    private var links: [UUID: UInt32] = [:]
    private var centrals: [UInt32: CBCentral] = [:]
    private var subscriptions: [UInt32: Set<Int>] = [:]
    private var nextLink: UInt32 = 1
    /// The pushes running: the chunk the stack did not take yet (nil: the
    /// next one is due).
    private var pushes: [PushKey: Data?] = [:]

    init(serviceUUID: CBUUID, specs: [BleCharacteristicSpec], queue: DispatchQueue) {
        self.serviceUUID = serviceUUID
        self.specs = specs
        self.queue = queue
        super.init()
    }

    func start(timeoutMs: UInt64) -> BleStartFailure? {
        startSemaphore = DispatchSemaphore(value: 0)
        startFailure = nil
        peripheral = CBPeripheralManager(delegate: self, queue: queue)
        let timeout = DispatchTime.now() + .milliseconds(Int(clamping: timeoutMs))
        if startSemaphore?.wait(timeout: timeout) == .timedOut {
            startFailure = BleStartFailure(
                code: BleFailureCode.timeout, message: "GATT server start timed out")
        }
        if startFailure == nil { started = true }
        return startFailure
    }

    func stop() {
        if let service = service {
            peripheral?.remove(service)
        }
        service = nil
        peripheral?.delegate = nil
        peripheral = nil
        queue.async {
            self.links = [:]
            self.centrals = [:]
            self.subscriptions = [:]
            self.pushes = [:]
        }
        bleLog("amboss.ble: server closed")
    }

    func kickPush(link: UInt32, characteristic: Int) {
        queue.async {
            guard self.centrals[link] != nil, self.characteristics.indices.contains(characteristic) else { return }
            let key = PushKey(link: link, characteristic: characteristic)
            if self.pushes[key] == nil {
                self.pushes[key] = .some(nil)
            }
            if let peripheral = self.peripheral {
                self.pump(peripheral)
            }
        }
    }

    // MARK: - start

    func peripheralManagerDidUpdateState(_ peripheral: CBPeripheralManager) {
        if let failure = bleStateFailure(peripheral.state) {
            if started {
                // Every central's link went with the stack.
                bleLog("amboss.ble: server: bluetooth down (\(failure.message))")
                links = [:]
                centrals = [:]
                subscriptions = [:]
                pushes = [:]
                ambossBleOnBluetoothDown()
            } else {
                startFailure = failure
                startSemaphore?.signal()
            }
            return
        }
        guard peripheral.state == .poweredOn, service == nil else { return }
        characteristics = specs.map { spec in
            CBMutableCharacteristic(
                type: spec.uuid, properties: spec.cbProperties, value: spec.value,
                permissions: spec.permissions)
        }
        let service = CBMutableService(type: serviceUUID, primary: true)
        service.characteristics = characteristics
        self.service = service
        peripheral.add(service)
    }

    func peripheralManager(_ peripheral: CBPeripheralManager, didAdd service: CBService, error: Error?) {
        if let error = error {
            startFailure = BleStartFailure(
                code: BleFailureCode.refused, message: "GATT service add failed: \(error.localizedDescription)")
        } else {
            bleLog("amboss.ble: server open (\(characteristics.count) characteristics)")
        }
        startSemaphore?.signal()
    }

    // MARK: - links

    private func index(of characteristic: CBCharacteristic) -> Int? {
        characteristics.firstIndex { $0.uuid == characteristic.uuid }
    }

    /// `central`'s link, minted (and reported connected, with its MTU) when
    /// it is first heard from.
    private func link(for central: CBCentral) -> UInt32 {
        if let link = links[central.identifier] { return link }
        let link = nextLink
        nextLink &+= 1
        links[central.identifier] = link
        centrals[link] = central
        bleLog("amboss.ble: server: central \(central.identifier.uuidString.prefix(8)) is link \(link)")
        ambossBleOnConnected(link)
        ambossBleOnMtu(link, UInt16(clamping: central.maximumUpdateValueLength + 3))
        return link
    }

    private func forget(_ link: UInt32) {
        guard let central = centrals.removeValue(forKey: link) else { return }
        links[central.identifier] = nil
        subscriptions[link] = nil
        pushes = pushes.filter { $0.key.link != link }
        ambossBleOnDisconnected(link)
    }

    // MARK: - writes and reads

    func peripheralManager(_ peripheral: CBPeripheralManager, didReceiveWrite requests: [CBATTRequest]) {
        // A long write arrives as several requests with increasing offsets
        // in one callback, per central and characteristic: those are
        // prepared and executed; a lone request at offset 0 is a write.
        struct Target: Hashable {
            let central: UUID
            let uuid: CBUUID
        }
        var order: [Target] = []
        var byTarget: [Target: (link: UInt32, index: Int, chunks: [CBATTRequest])] = [:]
        for request in requests {
            guard let index = index(of: request.characteristic) else { continue }
            let target = Target(central: request.central.identifier, uuid: request.characteristic.uuid)
            if byTarget[target] == nil {
                order.append(target)
                byTarget[target] = (link(for: request.central), index, [])
            }
            byTarget[target]?.chunks.append(request)
        }
        for target in order {
            guard let entry = byTarget[target] else { continue }
            let (link, index, chunks) = entry
            if chunks.count == 1, let only = chunks.first, only.offset == 0 {
                let value = only.value ?? Data()
                value.withUnsafeBytes { raw in
                    ambossBleOnWrite(link, Int32(index), raw.bindMemory(to: UInt8.self).baseAddress, raw.count)
                }
                continue
            }
            for chunk in chunks.sorted(by: { $0.offset < $1.offset }) {
                let value = chunk.value ?? Data()
                value.withUnsafeBytes { raw in
                    ambossBleOnPrepare(
                        link, Int32(index), UInt16(clamping: chunk.offset),
                        raw.bindMemory(to: UInt8.self).baseAddress, raw.count)
                }
            }
            ambossBleOnExecute(link, true)
        }
        // One response per callback, to its first request; a write without
        // response makes nothing of it.
        if let first = requests.first {
            peripheral.respond(to: first, withResult: .success)
        }
        pump(peripheral)
    }

    func peripheralManager(_ peripheral: CBPeripheralManager, didReceiveRead request: CBATTRequest) {
        guard let index = index(of: request.characteristic) else {
            peripheral.respond(to: request, withResult: .attributeNotFound)
            return
        }
        // A read without a fixed value hands out the app's next value;
        // one long enough to continue by offset is the app's to avoid.
        guard request.offset == 0 else {
            peripheral.respond(to: request, withResult: .invalidOffset)
            return
        }
        let link = link(for: request.central)
        var buffer = [UInt8](repeating: 0, count: bleMaxAttValue)
        let length = buffer.withUnsafeMutableBufferPointer { out in
            ambossBleOnRead(link, Int32(index), out.baseAddress!, out.count)
        }
        guard length >= 0 else {
            peripheral.respond(to: request, withResult: .readNotPermitted)
            return
        }
        request.value = Data(buffer[0..<min(length, buffer.count)])
        peripheral.respond(to: request, withResult: .success)
    }

    // MARK: - subscriptions and pushes

    func peripheralManager(
        _ peripheral: CBPeripheralManager, central: CBCentral, didSubscribeTo characteristic: CBCharacteristic
    ) {
        guard let index = index(of: characteristic) else { return }
        let link = link(for: central)
        subscriptions[link, default: []].insert(index)
        // Asks the central for its fastest connection interval — a hint
        // only: the central decides, and Apple floors it at 15 ms.
        peripheral.setDesiredConnectionLatency(.low, for: central)
        bleLog("amboss.ble: server: link \(link) subscribed to characteristic \(index)")
        ambossBleOnSubscribe(link, Int32(index), specs[index].indicates ? 2 : 1)
    }

    func peripheralManager(
        _ peripheral: CBPeripheralManager, central: CBCentral, didUnsubscribeFrom characteristic: CBCharacteristic
    ) {
        guard let index = index(of: characteristic), let link = links[central.identifier] else { return }
        subscriptions[link]?.remove(index)
        pushes[PushKey(link: link, characteristic: index)] = nil
        bleLog("amboss.ble: server: link \(link) unsubscribed from characteristic \(index)")
        ambossBleOnSubscribe(link, Int32(index), 0)
        // CoreBluetooth reports no disconnect: a central that left its last
        // subscription is taken as gone.
        if subscriptions[link]?.isEmpty ?? true {
            forget(link)
        }
    }

    func peripheralManagerIsReady(toUpdateSubscribers peripheral: CBPeripheralManager) {
        pump(peripheral)
    }

    /// Pushes the chunks of every running push while the stack takes them.
    private func pump(_ peripheral: CBPeripheralManager) {
        for (key, waiting) in pushes {
            guard let central = centrals[key.link],
                characteristics.indices.contains(key.characteristic)
            else {
                pushes[key] = nil
                continue
            }
            let characteristic = characteristics[key.characteristic]
            var next = waiting
            while true {
                let chunk: Data
                if let waiting = next {
                    chunk = waiting
                } else {
                    var buffer = [UInt8](repeating: 0, count: bleMaxAttValue)
                    let length = buffer.withUnsafeMutableBufferPointer { out in
                        ambossBleOnPushNext(key.link, Int32(key.characteristic), out.baseAddress!, out.count)
                    }
                    guard length >= 0 else {
                        pushes[key] = nil
                        break
                    }
                    chunk = Data(buffer[0..<min(length, buffer.count)])
                }
                guard peripheral.updateValue(chunk, for: characteristic, onSubscribedCentrals: [central]) else {
                    pushes[key] = .some(chunk)
                    return
                }
                next = nil
                ambossBleOnPushDone(key.link, Int32(key.characteristic), true)
            }
        }
    }
}
