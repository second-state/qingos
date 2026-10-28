idf_component_register(SRCS "main.c" "camera.c" "voice.c" "diag.c"
                       INCLUDE_DIRS "." "tusb"
                       REQUIRES espressif__tinyusb espressif__usb_device_uac espressif__esp32-camera
                                espressif__esp_new_jpeg espressif__esp_codec_dev esp_driver_i2c esp_driver_i2s esp_driver_gpio esp_timer esp_partition)

# 声音组件开着 AS_PART，不往 TinyUSB 里塞自己的配置；这边把配置、它的头文件、描述符交给 TinyUSB。
# 描述符要编进 TinyUSB 的库里，放在 main 里链接时会被漏掉。
idf_component_get_property(tusb_lib espressif__tinyusb COMPONENT_LIB)
idf_component_get_property(uac_dir espressif__usb_device_uac COMPONENT_DIR)
target_include_directories(${tusb_lib} PUBLIC "${COMPONENT_DIR}/tusb" "${uac_dir}/tusb_uac")
target_include_directories(${tusb_lib} PRIVATE "${COMPONENT_DIR}")
target_sources(${tusb_lib} PRIVATE "${COMPONENT_DIR}/usb_descriptors.c")

# 自检版：QATOM_SELFTEST=1 idf.py -B build-selftest build。不起 USB，日志走 USB 串口。
if(DEFINED ENV{QATOM_SELFTEST})
    target_compile_definitions(${COMPONENT_LIB} PRIVATE QATOM_SELFTEST=1)
endif()
