import CoreBluetooth
import Foundation

/// The GATT client: the links this phone opened, on ONE central (a manager
/// per session was dropped with its disconnect still in flight, and the
/// next connect to the same peer hung under it). Every operation blocks the
/// calling (Rust) thread until the stack answered, one operation per link
/// at a time; what the peer pushes and a link's drop go up through
/// `amboss_ble_on_notified` / `amboss_ble_on_link_down` from the queue. The
/// scan window (`scanWindow`) runs on the same central, one at a time.
final class BleGattClient: NSObject, CBCentralManagerDelegate, CBPeripheralDelegate {
    static let shared = BleGattClient()

    /// What a blocked operation waits for; answered on the queue.
    private final class Waiter {
        enum Kind: Equatable {
            case connect
            case services
            case characteristics
            case read(Int)
            case write(Int)
            case ready
            case subscribe(Int)
        }

        let kind: Kind
        let semaphore = DispatchSemaphore(value: 0)
        var result: Result<Data, BleStartFailure>?

        init(_ kind: Kind) { self.kind = kind }

        func answer(_ result: Result<Data, BleStartFailure>) {
            guard self.result == nil else { return }
            self.result = result
            semaphore.signal()
        }
    }

    /// One link this phone opened: the spec's characteristics in its order
    /// (nil where the peer lacks one).
    private final class Link {
        let id: UInt32
        let peripheral: CBPeripheral
        var service: CBService?
        var characteristics: [CBCharacteristic?] = []
        var waiter: Waiter?

        init(id: UInt32, peripheral: CBPeripheral) {
            self.id = id
            self.peripheral = peripheral
        }
    }

    private let queue = bleQueue
    private var central: CBCentralManager!
    /// Waiting for the radio to report in.
    private var powerWaiters: [Waiter] = []
    private var links: [UInt32: Link] = [:]
    private var byPeripheral: [UUID: UInt32] = [:]
    private var nextId: UInt32 = 1
    /// A scan running on the central: for one identifier (a connect's), or
    /// a window reporting every advertiser.
    private var connectScan: (id: UUID, waiter: Waiter)?
    private var window: (grace: UInt64, waiter: Waiter, graceArmed: Bool)?
    /// One scan at a time on the central.
    private let scanLock = NSLock()

    private override init() {
        super.init()
        central = CBCentralManager(delegate: self, queue: queue)
    }

    // MARK: - the entries' side (blocking)

    func connect(_ id: UUID, service: CBUUID, characteristics uuids: [CBUUID], timeoutMs: UInt64)
        -> Result<Data, BleStartFailure>
    {
        let deadline = DispatchTime.now() + .milliseconds(Int(clamping: timeoutMs))
        if let failure = awaitPower(until: deadline) { return .failure(failure) }
        guard let peripheral = find(id, service: service, until: deadline) else {
            return .failure(
                BleStartFailure(code: BleFailureCode.notFound, message: "connect: \(id.uuidString.prefix(8)) is not around"))
        }
        let link = Link(id: 0, peripheral: peripheral)
        // Connect.
        var step = Waiter(.connect)
        queue.sync {
            link.waiter = step
            peripheral.delegate = self
            self.byPeripheral[id] = 0
            self.links[0] = link
            if peripheral.state == .connected {
                step.answer(.success(Data()))
            } else {
                self.central.connect(peripheral, options: nil)
            }
        }
        if case .failure(let failure) = wait(step, on: link, until: deadline, what: "connect") {
            drop(link, cancel: true)
            return .failure(failure)
        }
        // Discover the service.
        step = Waiter(.services)
        queue.sync {
            link.waiter = step
            peripheral.discoverServices([service])
        }
        if case .failure(let failure) = wait(step, on: link, until: deadline, what: "service discovery") {
            drop(link, cancel: true)
            return .failure(failure)
        }
        let found: CBService? = queue.sync { peripheral.services?.first { $0.uuid == service } }
        guard let found = found else {
            drop(link, cancel: true)
            return .failure(
                BleStartFailure(code: BleFailureCode.notFound, message: "connect: service \(service) not on the peer"))
        }
        // Discover the characteristics.
        step = Waiter(.characteristics)
        queue.sync {
            link.service = found
            link.waiter = step
            peripheral.discoverCharacteristics(uuids, for: found)
        }
        if case .failure(let failure) = wait(step, on: link, until: deadline, what: "characteristic discovery") {
            drop(link, cancel: true)
            return .failure(failure)
        }
        // The link is open.
        return queue.sync {
            let id = self.nextId
            self.nextId &+= 1
            self.links[0] = nil
            let opened = Link(id: id, peripheral: peripheral)
            opened.service = found
            opened.characteristics = uuids.map { uuid in found.characteristics?.first { $0.uuid == uuid } }
            self.links[id] = opened
            self.byPeripheral[peripheral.identifier] = id
            let mtu = peripheral.maximumWriteValueLength(for: .withoutResponse) + 3
            bleLog("amboss.ble: client: link \(id) to \(peripheral.identifier.uuidString.prefix(8)) open (mtu \(mtu))")
            var facts = Data()
            facts.append(contentsOf: withUnsafeBytes(of: id.bigEndian) { [UInt8]($0) })
            facts.append(contentsOf: withUnsafeBytes(of: UInt16(clamping: mtu).bigEndian) { [UInt8]($0) })
            facts.append(contentsOf: opened.characteristics.map { $0 != nil ? 1 : 0 })
            facts.append(
                contentsOf: opened.characteristics.map { $0?.properties.contains(.indicate) == true ? 1 : 0 })
            return .success(facts)
        }
    }

    func read(link id: UInt32, characteristic index: Int, timeoutMs: UInt64) -> Result<Data, BleStartFailure> {
        operate(id, index, timeoutMs, .read(index), "read") { link, target in
            link.peripheral.readValue(for: target)
        }
    }

    func write(link id: UInt32, characteristic index: Int, value: Data, withResponse: Bool, timeoutMs: UInt64)
        -> BleStartFailure?
    {
        if withResponse {
            switch operate(id, index, timeoutMs, .write(index), "write", { link, target in
                link.peripheral.writeValue(value, for: target, type: .withResponse)
            }) {
            case .success:
                return nil
            case .failure(let failure):
                return failure
            }
        }
        // Without response, paced by the stack: written at once when it can
        // take one, else once it says it is ready.
        final class Box {
            var written = false
        }
        let box = Box()
        let result = operate(id, index, timeoutMs, .ready, "write") { link, target in
            if link.peripheral.canSendWriteWithoutResponse {
                link.peripheral.writeValue(value, for: target, type: .withoutResponse)
                box.written = true
                link.waiter?.answer(.success(Data()))
            }
        }
        switch result {
        case .failure(let failure):
            return failure
        case .success:
            if box.written { return nil }
            let written: Bool = queue.sync {
                guard let link = self.links[id], link.characteristics.indices.contains(index),
                    let target = link.characteristics[index], link.peripheral.state == .connected
                else { return false }
                link.peripheral.writeValue(value, for: target, type: .withoutResponse)
                return true
            }
            return written ? nil : BleStartFailure(code: BleFailureCode.linkDropped, message: "write: link \(id) is gone")
        }
    }

    func subscribe(link id: UInt32, characteristic index: Int, timeoutMs: UInt64) -> Result<UInt8, BleStartFailure> {
        let properties: CBCharacteristicProperties? = queue.sync {
            self.links[id]?.characteristics.indices.contains(index) == true
                ? self.links[id]?.characteristics[index]?.properties : nil
        }
        guard let properties = properties else {
            return .failure(
                BleStartFailure(code: BleFailureCode.notFound, message: "subscribe: characteristic \(index) is not on link \(id)"))
        }
        guard properties.contains(.indicate) || properties.contains(.notify) else {
            return .failure(
                BleStartFailure(code: BleFailureCode.notFound, message: "subscribe: characteristic \(index) pushes nothing"))
        }
        let result = operate(id, index, timeoutMs, .subscribe(index), "subscribe") { link, target in
            if target.isNotifying {
                link.waiter?.answer(.success(Data()))
            } else {
                link.peripheral.setNotifyValue(true, for: target)
            }
        }
        return result.map { _ in properties.contains(.indicate) ? 2 : 1 }
    }

    func disconnect(link id: UInt32) {
        let link: Link? = queue.sync { self.links[id] }
        guard let link = link else { return }
        bleLog("amboss.ble: client: link \(id) closed")
        drop(link, cancel: true)
    }

    func scanWindow(service: CBUUID, windowMs: UInt64, graceMs: UInt64) -> BleStartFailure? {
        let deadline = DispatchTime.now() + .milliseconds(Int(clamping: windowMs))
        if let failure = awaitPower(until: deadline) { return failure }
        scanLock.lock()
        defer { scanLock.unlock() }
        let waiter = Waiter(.ready)
        queue.sync {
            self.window = (graceMs, waiter, false)
            self.central.scanForPeripherals(withServices: [service], options: nil)
        }
        bleLog("amboss.ble: scan: window of \(windowMs) ms")
        // The window ends at its deadline, or at the grace after the first
        // advertiser; both end up here.
        _ = waiter.semaphore.wait(timeout: deadline)
        queue.sync {
            self.window = nil
            if self.connectScan == nil {
                self.central.stopScan()
            }
        }
        return nil
    }

    // MARK: - the blocking helpers

    /// Waits for the radio to report in; its failure when it is not usable.
    private func awaitPower(until deadline: DispatchTime) -> BleStartFailure? {
        let waiter = Waiter(.ready)
        let state: CBManagerState = queue.sync {
            let state = self.central.state
            if state == .unknown || state == .resetting {
                self.powerWaiters.append(waiter)
            }
            return state
        }
        if state == .unknown || state == .resetting {
            if waiter.semaphore.wait(timeout: deadline) == .timedOut {
                return BleStartFailure(code: BleFailureCode.timeout, message: "the radio did not report in")
            }
        }
        return bleStateFailure(queue.sync { self.central.state })
    }

    /// The peripheral `id`: one a scan saw, one the system knows, or one a
    /// scan for `service` finds before `deadline`.
    private func find(_ id: UUID, service: CBUUID, until deadline: DispatchTime) -> CBPeripheral? {
        if let known = BlePeripherals.get(id) { return known }
        let retrieved: CBPeripheral? = queue.sync { self.central.retrievePeripherals(withIdentifiers: [id]).first }
        if let retrieved = retrieved { return retrieved }
        scanLock.lock()
        defer { scanLock.unlock() }
        let waiter = Waiter(.connect)
        queue.sync {
            self.connectScan = (id, waiter)
            self.central.scanForPeripherals(withServices: [service], options: nil)
        }
        _ = waiter.semaphore.wait(timeout: deadline)
        queue.sync {
            self.connectScan = nil
            if self.window == nil {
                self.central.stopScan()
            }
        }
        return BlePeripherals.get(id)
    }

    /// Runs `start` on `link`'s characteristic `index` with a waiter of
    /// `kind` installed, and waits for its answer.
    private func operate(
        _ id: UInt32, _ index: Int, _ timeoutMs: UInt64, _ kind: Waiter.Kind, _ what: String,
        _ start: @escaping (Link, CBCharacteristic) -> Void
    ) -> Result<Data, BleStartFailure> {
        let deadline = DispatchTime.now() + .milliseconds(Int(clamping: timeoutMs))
        let waiter = Waiter(kind)
        let prepared: Result<Link, BleStartFailure> = queue.sync {
            guard let link = self.links[id] else {
                return .failure(BleStartFailure(code: BleFailureCode.linkDropped, message: "\(what): link \(id) is gone"))
            }
            guard link.characteristics.indices.contains(index), let target = link.characteristics[index] else {
                return .failure(
                    BleStartFailure(code: BleFailureCode.notFound, message: "\(what): characteristic \(index) is not on link \(id)"))
            }
            guard link.peripheral.state == .connected else {
                return .failure(BleStartFailure(code: BleFailureCode.linkDropped, message: "\(what): link \(id) dropped"))
            }
            link.waiter = waiter
            start(link, target)
            return .success(link)
        }
        switch prepared {
        case .failure(let failure):
            return .failure(failure)
        case .success(let link):
            return wait(waiter, on: link, until: deadline, what: what)
        }
    }

    private func wait(_ waiter: Waiter, on link: Link, until deadline: DispatchTime, what: String)
        -> Result<Data, BleStartFailure>
    {
        if waiter.semaphore.wait(timeout: deadline) == .timedOut {
            queue.sync {
                if link.waiter === waiter { link.waiter = nil }
            }
            return .failure(BleStartFailure(code: BleFailureCode.timeout, message: "\(what) timed out"))
        }
        return queue.sync {
            if link.waiter === waiter { link.waiter = nil }
            return waiter.result ?? .failure(BleStartFailure(code: BleFailureCode.refused, message: "\(what): no answer"))
        }
    }

    /// Forgets `link`, failing what waits on it; `cancel` closes its
    /// connection.
    private func drop(_ link: Link, cancel: Bool) {
        queue.sync {
            self.links[link.id] = nil
            if self.byPeripheral[link.peripheral.identifier] == link.id {
                self.byPeripheral[link.peripheral.identifier] = nil
            }
            link.waiter?.answer(.failure(BleStartFailure(code: BleFailureCode.linkDropped, message: "the link closed")))
            link.waiter = nil
            if cancel, link.peripheral.state != .disconnected {
                self.central.cancelPeripheralConnection(link.peripheral)
            }
        }
    }

    // MARK: - the central's delegate (on the queue)

    private func link(of peripheral: CBPeripheral) -> Link? {
        byPeripheral[peripheral.identifier].flatMap { links[$0] }
    }

    func centralManagerDidUpdateState(_ central: CBCentralManager) {
        if central.state != .unknown, central.state != .resetting {
            powerWaiters.forEach { $0.answer(.success(Data())) }
            powerWaiters = []
        }
        if bleStateFailure(central.state) != nil {
            // Every link went with the stack.
            let gone = Array(links.values)
            links = [:]
            byPeripheral = [:]
            for link in gone {
                link.waiter?.answer(.failure(BleStartFailure(code: BleFailureCode.linkDropped, message: "Bluetooth went down")))
                link.waiter = nil
                if link.id != 0 { ambossBleOnLinkDown(link.id) }
            }
            connectScan?.waiter.answer(.failure(BleStartFailure(code: BleFailureCode.poweredOff, message: "Bluetooth went down")))
            window?.waiter.answer(.success(Data()))
        }
    }

    func centralManager(
        _ central: CBCentralManager, didDiscover peripheral: CBPeripheral, advertisementData: [String: Any],
        rssi RSSI: NSNumber
    ) {
        BlePeripherals.note(peripheral)
        if let scan = connectScan, scan.id == peripheral.identifier {
            scan.waiter.answer(.success(Data()))
        }
        guard var window = window else { return }
        let uuids16 = bleUuids16(of: advertisementData)
        peripheral.identifier.uuidString.withCString { address in
            uuids16.withUnsafeBufferPointer { buffer in
                ambossBleOnAdvertSeen(address, RSSI.int32Value, buffer.baseAddress, buffer.count)
            }
        }
        if window.grace > 0, !window.graceArmed {
            window.graceArmed = true
            self.window = window
            let waiter = window.waiter
            queue.asyncAfter(deadline: .now() + .milliseconds(Int(clamping: window.grace))) {
                waiter.answer(.success(Data()))
            }
        }
    }

    func centralManager(_ central: CBCentralManager, didConnect peripheral: CBPeripheral) {
        guard let link = link(of: peripheral), link.waiter?.kind == .connect else { return }
        link.waiter?.answer(.success(Data()))
    }

    func centralManager(_ central: CBCentralManager, didFailToConnect peripheral: CBPeripheral, error: Error?) {
        guard let link = link(of: peripheral) else { return }
        link.waiter?.answer(
            .failure(
                error.map { bleErrorFailure($0, "connect") }
                    ?? BleStartFailure(code: BleFailureCode.refused, message: "connect failed")))
    }

    func centralManager(_ central: CBCentralManager, didDisconnectPeripheral peripheral: CBPeripheral, error: Error?) {
        guard let link = link(of: peripheral) else { return }
        bleLog(
            "amboss.ble: client: link \(link.id) to \(peripheral.identifier.uuidString.prefix(8)) dropped: "
                + (error?.localizedDescription ?? "no error"))
        links[link.id] = nil
        byPeripheral[peripheral.identifier] = nil
        link.waiter?.answer(.failure(BleStartFailure(code: BleFailureCode.linkDropped, message: "the link dropped")))
        link.waiter = nil
        if link.id != 0 { ambossBleOnLinkDown(link.id) }
    }

    // MARK: - the peripheral's delegate (on the queue)

    func peripheral(_ peripheral: CBPeripheral, didDiscoverServices error: Error?) {
        guard let link = link(of: peripheral), link.waiter?.kind == .services else { return }
        if let error = error {
            link.waiter?.answer(.failure(bleErrorFailure(error, "service discovery")))
        } else {
            link.waiter?.answer(.success(Data()))
        }
    }

    func peripheral(_ peripheral: CBPeripheral, didDiscoverCharacteristicsFor service: CBService, error: Error?) {
        guard let link = link(of: peripheral), link.waiter?.kind == .characteristics else { return }
        if let error = error {
            link.waiter?.answer(.failure(bleErrorFailure(error, "characteristic discovery")))
        } else {
            link.waiter?.answer(.success(Data()))
        }
    }

    func peripheral(_ peripheral: CBPeripheral, didUpdateValueFor characteristic: CBCharacteristic, error: Error?) {
        guard let link = link(of: peripheral), let index = link.characteristics.firstIndex(where: { $0 === characteristic })
        else { return }
        if let waiter = link.waiter, waiter.kind == .read(index) {
            if let error = error {
                waiter.answer(.failure(bleErrorFailure(error, "read")))
            } else {
                waiter.answer(.success(characteristic.value ?? Data()))
            }
            return
        }
        // Not an answer to a read: the peer pushed it.
        guard error == nil else { return }
        let value = characteristic.value ?? Data()
        value.withUnsafeBytes { raw in
            ambossBleOnNotified(link.id, Int32(index), raw.bindMemory(to: UInt8.self).baseAddress, raw.count)
        }
    }

    func peripheral(_ peripheral: CBPeripheral, didWriteValueFor characteristic: CBCharacteristic, error: Error?) {
        guard let link = link(of: peripheral), let index = link.characteristics.firstIndex(where: { $0 === characteristic }),
            let waiter = link.waiter, waiter.kind == .write(index)
        else { return }
        if let error = error {
            waiter.answer(.failure(bleErrorFailure(error, "write")))
        } else {
            waiter.answer(.success(Data()))
        }
    }

    func peripheralIsReady(toSendWriteWithoutResponse peripheral: CBPeripheral) {
        guard let link = link(of: peripheral), link.waiter?.kind == .ready else { return }
        link.waiter?.answer(.success(Data()))
    }

    func peripheral(
        _ peripheral: CBPeripheral, didUpdateNotificationStateFor characteristic: CBCharacteristic, error: Error?
    ) {
        guard let link = link(of: peripheral), let index = link.characteristics.firstIndex(where: { $0 === characteristic }),
            let waiter = link.waiter, waiter.kind == .subscribe(index)
        else { return }
        if let error = error {
            waiter.answer(.failure(bleErrorFailure(error, "subscribe")))
        } else if !characteristic.isNotifying {
            waiter.answer(.failure(BleStartFailure(code: BleFailureCode.refused, message: "subscribe: the peer refused")))
        } else {
            waiter.answer(.success(Data()))
        }
    }
}
