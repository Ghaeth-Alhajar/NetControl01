package com.netmanager.app

data class LocalNetworkSnapshot(
    val isConnected: Boolean,
    val ssid: String,
    val localIp: String,
    val gatewayIp: String,
    val dnsServers: String,
    val linkSpeedMbps: Int,
    val rssiDbm: Int,
    val signalPercent: Int,
    val frequencyMhz: Int
)

data class NetworkDevice(
    val ip: String,
    val mac: String,
    val hostname: String,
    val customNickname: String?,
    val vendor: String,
    val latencyMs: Int,
    val openServices: String,
    val isGateway: Boolean,
    val isBlocked: Boolean,
    val downloadLimitKbps: Int,
    val uploadLimitKbps: Int,
    val statusText: String
) {
    fun displayName(): String {
        return if (!customNickname.isNullOrBlank()) {
            "$customNickname ($hostname)"
        } else {
            hostname
        }
    }
}
