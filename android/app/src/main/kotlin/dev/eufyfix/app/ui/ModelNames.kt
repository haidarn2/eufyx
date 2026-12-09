package dev.eufyfix.app.ui

/** eufy's own product names by model code (from its app's device plugins). */
private val MODEL_NAMES = mapOf(
    "T8001" to "HomeBase", "T8002" to "HomeBase E", "T8010" to "HomeBase 2", "T8020" to "Wi-Fi Doorbell Chime",
    "T8021" to "Wi-Fi Bridge & Doorbell Chime", "T8023" to "MiniBase Chime", "T8024" to "Video Doorbell Chime (WiFi Repeater)", "T8025" to "HomeBase Mini",
    "T8026" to "Wi-Fi Doorbell Chime 2", "T8028" to "eufy Doorbell Chime mini", "T8030" to "HomeBase 3", "T8111" to "eufyCam",
    "T8112" to "eufyCam E", "T8113" to "eufyCam 2C", "T8114" to "eufyCam 2", "T8115" to "eufyCam C38",
    "T8119" to "eufyCam C33", "T8122" to "SoloCam L20", "T8123" to "SoloCam L40", "T8124" to "SoloCam S40",
    "T8124R" to "SoloCam S230", "T8126" to "eufy 4G LTE Cam E10", "T8130" to "SoloCam E20", "T8131" to "SoloCam E40",
    "T8134" to "SoloCam C20", "T8140" to "eufyCam 2 Pro", "T8142" to "eufyCam 2C Pro", "T8144" to "eufyCam E40",
    "T814X" to "eufyCam C37", "T8150" to "4G Starlight Camera", "T8151" to "4G Starlight Camera", "T8160" to "eufyCam 3",
    "T8161" to "eufyCam 3C", "T8162" to "eufyCam S3 Pro", "T8165" to "eufyCam C39", "T8170" to "SoloCam S340", "T8170E" to "SoloCam S340",
    "T8171" to "eufy SoloCam E30", "T8172" to "eufyCam S4", "T8173" to "SoloCam E42", "T8174" to "eufyCam E52",
    "T817L" to "eufyCam C31", "T8180" to "SoloCam E50", "T8191" to "SoloCam E60", "T81A0" to "Solar Wall Light Cam S120",
    "T8200" to "Video Doorbell 2K", "T8200X" to "Video Doorbell 2K", "T8201" to "Video Doorbell 1080p", "T8201X" to "Video Doorbell 1080p",
    "T8202" to "Video Doorbell 2C", "T8203" to "Video Doorbell Dual (Wired)", "T8210" to "Video Doorbell 2K", "T8210C" to "Video Doorbell 2K",
    "T8213" to "Video Doorbell Dual S330", "T8214" to "Video Doorbell E340", "T8215" to "Video Doorbell S4", "T8217" to "Video Doorbell C45",
    "T8220" to "Video Doorbell 1080p slim", "T8221" to "Video Doorbell 2E", "T8222" to "Video Doorbell 1080p", "T8223" to "Video Doorbell C31",
    "T8224" to "Video Doorbell C30", "T8400" to "Indoor Cam 2K", "T8401" to "Indoor Cam 1080p", "T8404" to "Window Camera E10",
    "T8410" to "Indoor Cam Pan&Tilt 2K", "T8410C" to "Indoor Cam Pan&Tilt 2K", "T8411" to "Indoor Cam Pan&Tilt 1080p", "T8414" to "Indoor Cam Mini",
    "T8416" to "4K Indoor Cam Dual", "T8417" to "Indoor Cam Pan&Tilt 4K", "T8419" to "IndoorCam C210", "T8420" to "Floodlight Cam 1080p",
    "T8420X" to "Floodlight Cam 1080p", "T8422" to "Floodlight Cam E", "T8423" to "Floodlight Cam 2 Pro", "T8424" to "Floodlight Cam 2K",
    "T8425" to "Floodlight Cam E340", "T8426" to "Floodlight Cam E30", "T8441" to "Outdoor Cam Pro", "T8442" to "Outdoor Cam",
    "T8450" to "Garage Door Sensor", "T8452" to "Floodlight Cam 2 Pro", "T8453" to "Garage-Control Cam Plus", "T8480" to "Things Cam X7",
    "T84A1" to "Wall Light Cam S100", "T8500" to "Smart Lock C100", "T8501" to "Smart Lock C110", "T8502" to "Smart Lock C210",
    "T8503" to "Retrofit Smart Lock R10", "T8504" to "Retrofit Smart Lock R20", "T8506" to "Smart Lock C220", "T8510" to "Smart Lock E130",
    "T8520" to "Smart Lock S230", "T8520P" to "Smart Lock S231", "T8530" to "Video Smart Lock S330", "T8531" to "Video Smart Lock E330",
    "T8532" to "Smart Lock E38", "T853A" to "Video Smart Lock S330", "T85D0" to "Smart Lock C30", "T85D2" to "Smart Lock C34",
    "T85F0" to "Smart Lock E31", "T85F1" to "Smart Lock E30", "T85F3" to "Smart Lock E33", "T85L0" to "Lever Smart Lock C33",
    "T85L1" to "Smart Lock C32", "T85M0" to "FamiLock E40", "T85M1" to "Smart Lock S4 Max", "T85P0" to "FamiLock E34",
    "T85P1" to "FamiLock E35", "T85V0" to "FamiLock S3 Max", "T8600" to "eufyCam Professional Solo", "T86C1" to "eufy Wall Light Cam S4",
    "T86P2" to "4G&Wi-Fi Spotlight Cam", "T87A0" to "eufy Smart Display E10", "T8900" to "Entry Sensor", "T8910" to "Motion Sensor",
    "T8920" to "Water and Freeze Sensor", "T8931" to "Smoke Alarm Listener", "T8960" to "Keypad", "T8970" to "Siren",
    "T8B00" to "SoloCam C210", "T8L60" to "eufy TrackLight Cam S1", "T8W11" to "IndoorCam C220", "T8W11C" to "IndoorCam C220",
    "T9000" to "HomeBase Professional S1", "T90E0" to "eufy Entry Sensor E20", "T90F0" to "eufy Flood&Freeze Sensor E20", "T90G0" to "eufy Glass Break Sensor E10",
    "T90K0" to "eufy Key Fob E10", "T90M0" to "eufy Motion Sensor E20", "T90P0" to "eufy Panic Button E10", "T90R0" to "eufy Indoor Siren E20",
    "T90R1" to "Outdoor Siren E20", "T90S0" to "eufy Smoke Sensor E10",
)

/** "T8172" → "eufyCam S4"; null when eufy has no name for it. A longer code falls back to its first five characters. */
internal fun modelName(model: String?): String? {
    val m = model?.trim()?.uppercase()?.ifEmpty { null } ?: return null
    return MODEL_NAMES[m] ?: MODEL_NAMES[m.take(5)]
}

/** "eufyCam S4 (T8172)": the name people know, the code in brackets; just the code when there's no name. */
internal fun modelLabel(model: String?): String? {
    val m = model?.trim()?.ifEmpty { null } ?: return null
    return modelName(m)?.let { "$it ($m)" } ?: m
}
