use log::{error, info};
use std::ffi::c_void;
use std::sync::mpsc::Sender;
use std::{thread, time::Duration};

// 定义传递给 Rust 蓝牙线程的数据枚举
pub enum HidDeviceEvent {
    Mouse([u8; 4]),
    Keyboard([u8; 8]),
}

pub fn start_hid_host_driver_task(tx: Sender<HidDeviceEvent>) {
    thread::spawn(move || {
        info!("Starting USB HID Host Driver Task...");
        unsafe {
            // 将 Sender 包装进 Box 并转换为裸指针，传给 C 回调
            let tx_box = Box::new(tx);
            let tx_pointer = Box::into_raw(tx_box) as *mut c_void;
            
            let hid_host_config = esp_idf_sys::hid::hid_host_driver_config_t {
                create_background_task: true,
                task_priority: 5,
                stack_size: 4096,
                core_id: 0,
                callback: Some(hid_host_driver_event_callback),
                callback_arg: tx_pointer,
            };

            if esp_idf_sys::hid::hid_host_install(&hid_host_config) != esp_idf_sys::ESP_OK {
                error!("Failed to install HID Host Driver");
                return;
            }
            info!("HID Host Driver installed successfully, waiting for devices...");
            
            loop {
                thread::sleep(Duration::from_secs(1));
            }
        }
    });
}

// ==================== 🔌 ESP-IDF HID Host 底层 C 语言回调函数 ====================

unsafe extern "C" fn hid_host_interface_event_callback(
    hid_dev_handle: esp_idf_sys::hid::hid_host_device_handle_t,
    event: esp_idf_sys::hid::hid_host_interface_event_t,
    arg: *mut c_void,
) {
    if arg.is_null() { return; }

    let tx = &*(arg as *mut Sender<HidDeviceEvent>);
    let mut raw_data = [0u8; 64];
    let mut actual_length: usize = 0;

    if event == esp_idf_sys::hid::hid_host_interface_event_t_HID_HOST_INTERFACE_EVENT_INPUT_REPORT {
        if esp_idf_sys::hid::hid_host_device_get_raw_input_report_data(
            hid_dev_handle,
            raw_data.as_mut_ptr(),
            raw_data.len(),
            &mut actual_length,
        ) != esp_idf_sys::ESP_OK
        {
            return;
        }

        match actual_length {
            4 => {
                let mut mouse_buf = [0u8; 4];
                mouse_buf.copy_from_slice(&raw_data[..4]);
                let _ = tx.send(HidDeviceEvent::Mouse(mouse_buf));
            }
            8 => {
                let mut kb_buf = [0u8; 8];
                kb_buf.copy_from_slice(&raw_data[..8]);
                let _ = tx.send(HidDeviceEvent::Keyboard(kb_buf));
            }
            _ => {}
        }
    } else if event == esp_idf_sys::hid::hid_host_interface_event_t_HID_HOST_INTERFACE_EVENT_DISCONNECTED {
        let _ = esp_idf_sys::hid::hid_host_device_close(hid_dev_handle);
    }
}

unsafe extern "C" fn hid_host_driver_event_callback(
    hid_dev_handle: esp_idf_sys::hid::hid_host_device_handle_t,
    event: esp_idf_sys::hid::hid_host_driver_event_t,
    arg: *mut c_void,
) {
    if arg.is_null() { return; }

    if event == esp_idf_sys::hid::hid_host_driver_event_t_HID_HOST_DRIVER_EVENT_CONNECTED {
        let dev_config = esp_idf_sys::hid::hid_host_device_config_t {
            callback: Some(hid_host_interface_event_callback),
            callback_arg: arg,
        };

        if esp_idf_sys::hid::hid_host_device_open(hid_dev_handle, &dev_config) != esp_idf_sys::ESP_OK {
            error!("Failed to open HID interface");
            return;
        }

        if esp_idf_sys::hid::hid_host_device_start(hid_dev_handle) != esp_idf_sys::ESP_OK {
            error!("Failed to start HID interface");
        }
    }
}