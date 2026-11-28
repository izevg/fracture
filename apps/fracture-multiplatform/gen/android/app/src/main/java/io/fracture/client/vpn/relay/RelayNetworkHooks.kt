package io.fracture.client.vpn.relay

import android.net.Network
import android.net.VpnService
import android.os.ParcelFileDescriptor
import android.util.Log
import java.net.InetAddress
import org.json.JSONArray

/**
 * Pure JVM-testable tracker of the active physical underlying network (`INTERNET` + `NOT_VPN`)
 * and monotonic `networkEpoch` required by `adapters/relay/mobile` (`NetworkHooks`).
 */
internal class UnderlyingNetworkTracker {
    private val lock = Any()
    private var epoch: Long = 0L
    private var activeNetworkId: Long? = null
    private var activeValidated: Boolean = false

    fun currentEpoch(): Long = synchronized(lock) { epoch }

    fun currentNetworkId(): Long? = synchronized(lock) { activeNetworkId }

    fun isEpochCurrent(candidateEpoch: Long): Boolean = synchronized(lock) {
        candidateEpoch > 0L && candidateEpoch == epoch && activeNetworkId != null
    }

    /**
     * Records availability or capability updates for [networkId].
     * Networks lacking `INTERNET` or carrying a VPN transport (`!notVpn`) are never selected;
     * if the currently active network loses those properties it is cleared and epoch increments.
     *
     * @return true when the selected physical network changed and `epoch` was bumped.
     */
    fun onNetworkUpdated(
        networkId: Long,
        hasInternet: Boolean,
        notVpn: Boolean,
        validated: Boolean,
        isDefaultNetwork: Boolean = false,
    ): Boolean = synchronized(lock) {
        val eligible = hasInternet && notVpn
        if (!eligible) {
            if (activeNetworkId == networkId) {
                activeNetworkId = null
                activeValidated = false
                epoch += 1L
                return@synchronized true
            }
            return@synchronized false
        }

        val current = activeNetworkId
        if (current == null) {
            activeNetworkId = networkId
            activeValidated = validated
            epoch += 1L
            return@synchronized true
        }
        if (current == networkId) {
            activeValidated = validated
            return@synchronized false
        }
        // Switch when a validated replacement arrives either over an unvalidated primary or
        // when ConnectivityManager switches the active default network.
        if (validated && (!activeValidated || isDefaultNetwork)) {
            activeNetworkId = networkId
            activeValidated = true
            epoch += 1L
            return@synchronized true
        }
        return@synchronized false
    }

    /** Removes [networkId] if it was the active physical network, bumping `epoch`. */
    fun onNetworkLost(networkId: Long): Boolean = synchronized(lock) {
        if (activeNetworkId == networkId) {
            activeNetworkId = null
            activeValidated = false
            epoch += 1L
            return@synchronized true
        }
        false
    }

    fun reset() = synchronized(lock) {
        activeNetworkId = null
        activeValidated = false
        epoch += 1L
    }
}

/**
 * Android implementation of frozen `adapters/relay/mobile.NetworkHooks`:
 * verifies `networkEpoch`, calls `VpnService.protect(fd)` and `Network.bindSocket(dup.fileDescriptor)`
 * before connect, and closes the temporary `ParcelFileDescriptor` dup while Go retains `fd`.
 */
internal class RelaySocketProtector : RelayHooksDelegate {
    private val stateLock = Any()

    @Volatile
    private var vpnService: VpnService? = null

    private val networkByHandle = HashMap<Long, Network>()
    val tracker = UnderlyingNetworkTracker()

    fun bindVpnService(service: VpnService) {
        vpnService = service
    }

    fun unbindVpnService(service: VpnService) {
        if (vpnService === service) {
            vpnService = null
        }
    }

    fun onPhysicalNetworkCapabilities(
        network: Network,
        hasInternet: Boolean,
        notVpn: Boolean,
        validated: Boolean,
        isDefaultNetwork: Boolean = false,
    ): Boolean = synchronized(stateLock) {
        val handle = network.networkHandle
        if (hasInternet && notVpn) {
            networkByHandle[handle] = network
        } else {
            networkByHandle.remove(handle)
        }
        tracker.onNetworkUpdated(handle, hasInternet, notVpn, validated, isDefaultNetwork)
    }

    fun onPhysicalNetworkLost(network: Network): Boolean = synchronized(stateLock) {
        val handle = network.networkHandle
        networkByHandle.remove(handle)
        tracker.onNetworkLost(handle)
    }

    fun activePhysicalNetwork(): Network? = synchronized(stateLock) {
        val id = tracker.currentNetworkId() ?: return@synchronized null
        networkByHandle[id]
    }

    fun clearNetworks() = synchronized(stateLock) {
        networkByHandle.clear()
        tracker.reset()
    }

    override fun protectAndBind(fd: Long, networkEpoch: Long): Boolean {
        if (fd < 0L || fd > Int.MAX_VALUE.toLong()) {
            return false
        }
        val service = vpnService ?: return false
        val network = synchronized(stateLock) {
            if (!tracker.isEpochCurrent(networkEpoch)) {
                return false
            }
            val id = tracker.currentNetworkId() ?: return false
            networkByHandle[id]
        } ?: return false

        return try {
            if (!service.protect(fd.toInt())) {
                Log.w(TAG, "VpnService.protect failed for relay fd=$fd")
                return false
            }
            // Temporary dup only: Go retains ownership of the original fd.
            ParcelFileDescriptor.fromFd(fd.toInt()).use { dup ->
                network.bindSocket(dup.fileDescriptor)
            }
            if (!tracker.isEpochCurrent(networkEpoch)) {
                Log.w(TAG, "Relay network epoch changed during bind; rejecting socket")
                return false
            }
            true
        } catch (error: Exception) {
            Log.w(TAG, "protectAndBind failed for fd=$fd", error)
            false
        }
    }

    override fun resolve(host: String, networkEpoch: Long): String {
        val trimmed = host.trim()
        require(trimmed.isNotEmpty()) { "Host must not be empty" }
        val network = synchronized(stateLock) {
            if (!tracker.isEpochCurrent(networkEpoch)) {
                throw IllegalStateException("Stale network epoch $networkEpoch")
            }
            val id = tracker.currentNetworkId()
                ?: throw IllegalStateException("No underlying physical network")
            networkByHandle[id]
                ?: throw IllegalStateException("Underlying network handle missing")
        }
        val addresses = network.getAllByName(trimmed)
        return formatResolvedAddressesJson(addresses.asList())
    }

    companion object {
        private const val TAG = "RelaySocketProtector"

        internal fun formatResolvedAddressesJson(addresses: List<InetAddress>): String {
            val array = JSONArray()
            for (addr in addresses) {
                val hostAddr = addr.hostAddress?.substringBefore('%')?.trim().orEmpty()
                if (hostAddr.isNotEmpty()) {
                    array.put(hostAddr)
                }
            }
            return array.toString()
        }
    }
}
