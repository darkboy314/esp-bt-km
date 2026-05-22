use log::{error, info};
use std::sync::mpsc::Sender;
use std::thread;

pub fn start_usb_host_task(usb_ready_tx: Sender<bool>) {
    thread::spawn(move || {
        info!("Starting USB Host Event Lib Task...");
        unsafe {
            let host_config = esp_idf_sys::usb_host_config_t {
                intr_flags: esp_idf_sys::ESP_INTR_FLAG_LEVEL1 as i32,
                ..Default::default()
            };
            
            // Install the USB Host library
            let usb_result = esp_idf_sys::usb_host_install(&host_config);
            let usb_install_ok = usb_result == esp_idf_sys::ESP_OK;
            
            if usb_install_ok {
                info!("USB Host client is installed");
            } else {
                error!("Failed to install USB Host library with error code: {}", usb_result);
            }
            
            // Notify the main thread of installation result
            let _ = usb_ready_tx.send(usb_install_ok);

            if usb_install_ok {
                loop {
                    let mut event_flags: u32 = 0;
                    let ret = esp_idf_sys::usb_host_lib_handle_events(500, &mut event_flags);
                    if ret != esp_idf_sys::ESP_OK && ret != esp_idf_sys::ESP_ERR_TIMEOUT {
                        error!("USB Host event handling error: {}", ret);
                        break;
                    }
                }
            }
        }
    });
}