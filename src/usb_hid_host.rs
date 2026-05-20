use log::{error, info};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::Sender;
use std::{thread, time::Duration};

static LAST_INPUT_TYPE: AtomicU8 = AtomicU8::new(UsbHidDeviceType::Unknown as u8);

#[repr(u8)]
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum UsbHidDeviceType {
    Unknown = 0,
    Keyboard = 1,
    Mouse = 2,
}

impl UsbHidDeviceType {
    fn from_u8(value: u8) -> Self {
        match value {
            1 => UsbHidDeviceType::Keyboard,
            2 => UsbHidDeviceType::Mouse,
            _ => UsbHidDeviceType::Unknown,
        }
    }
}

// 定义传递给 Rust 蓝牙线程的数据枚举
pub enum HidDeviceEvent {
    InputReport {
        len: usize,
        data: [u8; 64],
        device_type: UsbHidDeviceType,
    },
}

fn is_keyboard_report(data: &[u8]) -> bool {
    let payload = if data.len() >= 9 && data[0] != 0 && data[1] <= 0x07 && data[2] == 0 {
        &data[1..]
    } else {
        data
    };

    if payload.len() < 8 {
        return false;
    }

    if payload[0] > 0x07 || payload[1] != 0 {
        return false;
    }

    let mut valid_keycode_found = false;
    for &b in payload.iter().skip(2).take(6) {
        if b == 0 {
            continue;
        }
        if !(0x04..=0x65).contains(&b) {
            return false;
        }
        valid_keycode_found = true;
    }

    valid_keycode_found || payload[0] != 0
}

fn is_ambiguous_button_only(data: &[u8]) -> bool {
    let payload = if data.len() >= 9 && data[0] != 0 && data[1] <= 0x07 && data[2] == 0 {
        &data[1..]
    } else {
        data
    };

    payload.len() >= 4 && payload[0] <= 0x07 && payload.iter().skip(1).all(|&b| b == 0)
}

fn is_mouse_report(data: &[u8]) -> bool {
    let payload = if data.len() >= 5 && data[0] != 0 && data[1] & 0xe0 == 0 {
        &data[1..]
    } else {
        data
    };

    if payload.len() < 4 {
        return false;
    }

    payload[0] & 0xe0 == 0
}

fn classify_hid_input_report(
    hid_dev_handle: esp_idf_sys::hid::hid_host_device_handle_t,
) -> UsbHidDeviceType {
    let mut result = UsbHidDeviceType::Unknown;
    unsafe {
        let mut dev_params = esp_idf_sys::hid::hid_host_dev_params_t::default();
        if esp_idf_sys::hid::hid_host_device_get_params(hid_dev_handle, &mut dev_params)
            == esp_idf_sys::ESP_OK
        {
            match dev_params.proto {
                1 => {
                    LAST_INPUT_TYPE.store(UsbHidDeviceType::Keyboard as u8, Ordering::Relaxed);
                    result = UsbHidDeviceType::Keyboard;
                }
                2 => {
                    LAST_INPUT_TYPE.store(UsbHidDeviceType::Mouse as u8, Ordering::Relaxed);
                    result = UsbHidDeviceType::Mouse;
                }
                _ => {
                    result = UsbHidDeviceType::Unknown;
                }
            }
        }
    }

    result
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
    if arg.is_null() {
        return;
    }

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
        let device_type = classify_hid_input_report(hid_dev_handle);
        info!(
            "USB HID Get raw data len: {}, type: {:?}, data: {:?}",
            actual_length,
            device_type,
            &raw_data[..actual_length]
        );

        // 直接把原始数据丢给主线程，让主线程根据数据特征去解析
        let _ = tx.send(HidDeviceEvent::InputReport {
            len: actual_length,
            data: raw_data,
            device_type,
        });
    }
}

unsafe extern "C" fn hid_host_driver_event_callback(
    hid_dev_handle: esp_idf_sys::hid::hid_host_device_handle_t,
    event: esp_idf_sys::hid::hid_host_driver_event_t,
    arg: *mut c_void,
) {
    if arg.is_null() {
        return;
    }

    if event == esp_idf_sys::hid::hid_host_driver_event_t_HID_HOST_DRIVER_EVENT_CONNECTED {
        let dev_config = esp_idf_sys::hid::hid_host_device_config_t {
            callback: Some(hid_host_interface_event_callback),
            callback_arg: arg,
        };

        if esp_idf_sys::hid::hid_host_device_open(hid_dev_handle, &dev_config)
            != esp_idf_sys::ESP_OK
        {
            error!("Failed to open HID interface");
            return;
        }

        if esp_idf_sys::hid::hid_host_device_start(hid_dev_handle) != esp_idf_sys::ESP_OK {
            error!("Failed to start HID interface");
        }
    }
}
