import CoreBluetooth
import Foundation

private let bleStateQueue = DispatchQueue(label: "amboss.ble.state")

/// A central that only watches the system's Bluetooth state: on again after
/// it went down — restarted after its process crashed, or switched on again
/// — the advertiser, scans and links of before are gone, which is reported
/// (`amboss_ble_report_bluetooth_back`) so the app goes on the air again.
/// Watching starts with the first advertisement or sighting.
final class AmbossBleState: NSObject, CBCentralManagerDelegate {
    private static let shared = AmbossBleState()

    private var central: CBCentralManager?
    /// Whether Bluetooth went down since it was last on; read and written on
    /// `bleStateQueue`.
    private var bluetoothDown = false

    private override init() {
        super.init()
        central = CBCentralManager(delegate: self, queue: bleStateQueue)
    }

    /// Starts the watch, once per process.
    static func watch() {
        _ = shared
    }

    func centralManagerDidUpdateState(_ central: CBCentralManager) {
        if central.state == .poweredOn {
            if bluetoothDown {
                bluetoothDown = false
                bleLog("amboss.ble: bluetooth back on")
                ambossBleReportBluetoothBack()
            }
        } else if central.state == .poweredOff || central.state == .resetting {
            bluetoothDown = true
        }
    }
}
