# 声卡那一段用 qatom 的 voice.c，不另抄一份。
idf_component_register(SRCS "main.c" "../../qatom/main/voice.c" INCLUDE_DIRS "." "../../qatom/main"
                       REQUIRES espressif__esp-sr espressif__esp_codec_dev esp_driver_i2c esp_driver_i2s esp_timer esp_driver_usb_serial_jtag)
