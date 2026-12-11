import CoreBluetooth
import Foundation

/// Advertises a service and 16-bit service UUIDs. iOS silently drops
/// manufacturer data when advertising, so the service UUIDs are all an
/// advertisement carries; what fits the packet is the app's to choose.
final class BleAdvertiser: NSObject, CBPeripheralManagerDelegate {
    private let queue: DispatchQueue
    private var peripheral: CBPeripheralManager?
    private var startSemaphore: DispatchSemaphore?
    private var startFailure: BleStartFailure?
    private var pendingData: [String: Any]?

    init(queue: DispatchQueue) {
        self.queue = queue
        super.init()
    }

    func start(serviceId: String, uuids16: [UInt16], timeoutMs: UInt64) -> BleStartFailure? {
        startSemaphore = DispatchSemaphore(value: 0)
        startFailure = nil

        let uuid = CBUUID(string: serviceId)
        pendingData = [
            CBAdvertisementDataServiceUUIDsKey: [uuid]
                + uuids16.map { CBUUID(string: String(format: "%04X", $0)) },
        ]

        peripheral = CBPeripheralManager(delegate: self, queue: queue)
        let timeout = DispatchTime.now() + .milliseconds(Int(clamping: timeoutMs))
        if startSemaphore?.wait(timeout: timeout) == .timedOut {
            startFailure = BleStartFailure(
                code: BleFailureCode.timeout, message: "BLE advertise start timed out")
        }
        return startFailure
    }

    func stop() {
        peripheral?.stopAdvertising()
        peripheral = nil
        pendingData = nil
    }

    private func fail(_ code: Int32, _ message: String) {
        startFailure = BleStartFailure(code: code, message: message)
        startSemaphore?.signal()
    }

    func peripheralManagerDidUpdateState(_ peripheral: CBPeripheralManager) {
        switch peripheral.state {
        case .poweredOn:
            if let data = pendingData {
                peripheral.startAdvertising(data)
            } else {
                fail(BleFailureCode.refused, "Missing advertisement data")
            }
        case .poweredOff:
            fail(BleFailureCode.poweredOff, "Bluetooth powered off")
        case .unsupported:
            fail(BleFailureCode.notSupported, "Bluetooth not supported")
        case .unauthorized:
            fail(BleFailureCode.permissionDenied, "Bluetooth permission denied")
        case .resetting, .unknown:
            break
        @unknown default:
            fail(BleFailureCode.refused, "Bluetooth state unknown")
        }
    }

    func peripheralManagerDidStartAdvertising(_ peripheral: CBPeripheralManager, error: Error?) {
        if let error = error {
            startFailure = BleStartFailure(
                code: BleFailureCode.refused, message: error.localizedDescription)
            bleLog("amboss.ble: advertising failed to start: \(error.localizedDescription)")
        } else {
            bleLog("amboss.ble: advertising started")
        }
        startSemaphore?.signal()
    }

    /// Whether CoreBluetooth says the advert is on the air right now.
    var isAdvertising: Bool { peripheral?.isAdvertising ?? false }
}
