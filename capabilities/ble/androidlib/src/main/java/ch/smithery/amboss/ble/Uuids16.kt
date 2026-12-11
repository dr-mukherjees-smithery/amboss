package ch.smithery.amboss.ble

import android.bluetooth.le.ScanResult
import java.util.UUID

/** 16-bit service UUIDs: Bluetooth's base UUID with the 16 bits in place. */
internal object Uuids16 {
    private const val BASE_SUFFIX = "-0000-1000-8000-00805f9b34fb"

    fun uuid(value: Int): UUID = UUID.fromString(String.format("0000%04x%s", value, BASE_SUFFIX))

    /** The 16-bit service UUIDs [result]'s advertisement carries, in its order. */
    fun of(result: ScanResult): IntArray =
        (result.scanRecord?.serviceUuids ?: emptyList()).mapNotNull { parcel ->
            val text = parcel.uuid.toString()
            if (text.startsWith("0000") && text.endsWith(BASE_SUFFIX)) {
                text.substring(4, 8).toIntOrNull(16)
            } else {
                null
            }
        }.toIntArray()
}
