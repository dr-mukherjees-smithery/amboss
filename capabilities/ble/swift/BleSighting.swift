import CoreBluetooth
import Foundation

/// ONE continuous scan for a service: no connection, no read — every phone
/// advertising it is reported as it is seen (`amboss_ble_report_seen`: its
/// identifier, which a later write reaches, and the 16-bit service UUIDs its
/// advertisement carries), again whenever those change. Duplicates are
/// allowed (foreground only), so a phone's changed advertisement comes
/// through.
final class BleSighting: NSObject, CBCentralManagerDelegate {
    private let serviceUUID: CBUUID
    private var central: CBCentralManager?
    /// What each identifier was reported with; the peripherals kept so the
    /// system keeps them known for a write.
    private var reported: [UUID: [UInt16]] = [:]
    private var peripherals: [UUID: CBPeripheral] = [:]

    init(serviceUUID: CBUUID, queue: DispatchQueue) {
        self.serviceUUID = serviceUUID
        super.init()
        central = CBCentralManager(delegate: self, queue: queue)
    }

    func stop() {
        guard let central = central else { return }
        self.central = nil
        central.delegate = nil
        if central.state == .poweredOn {
            central.stopScan()
        }
        bleLog("amboss.ble: sighting stopped")
    }

    func centralManagerDidUpdateState(_ central: CBCentralManager) {
        guard central.state == .poweredOn, central === self.central else { return }
        bleLog("amboss.ble: sighting started")
        central.scanForPeripherals(
            withServices: [serviceUUID],
            options: [CBCentralManagerScanOptionAllowDuplicatesKey: true]
        )
    }

    func centralManager(
        _ central: CBCentralManager,
        didDiscover peripheral: CBPeripheral,
        advertisementData: [String: Any],
        rssi RSSI: NSNumber
    ) {
        let uuids16 = bleUuids16(of: advertisementData)
        let id = peripheral.identifier
        peripherals[id] = peripheral
        BlePeripherals.note(peripheral)
        guard reported[id] != uuids16 else { return }
        reported[id] = uuids16
        bleLog(
            "amboss.ble: sighting \(id.uuidString.prefix(8)) advertises \(uuids16.count) 16-bit UUIDs"
        )
        id.uuidString.withCString { address in
            uuids16.withUnsafeBufferPointer { buffer in
                ambossBleReportSeen(address, buffer.baseAddress, buffer.count)
            }
        }
    }
}

/// The 16-bit service UUIDs an advertisement carries, in its order.
func bleUuids16(of advertisementData: [String: Any]) -> [UInt16] {
    let uuids = advertisementData[CBAdvertisementDataServiceUUIDsKey] as? [CBUUID] ?? []
    return uuids.compactMap(bleUuid16)
}
