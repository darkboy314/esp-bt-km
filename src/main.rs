mod ble_hid;
mod usb_hid_host;
mod usb_host;

use log::{error, info};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::{thread, time::Duration};

use ble_hid::BleHidManager;
use usb_hid_host::{start_hid_host_driver_task, HidDeviceEvent, UsbHidDeviceType};
use usb_host::start_usb_host_task;

fn build_ble_mouse_report(data: &[u8]) -> Option<[u8; 4]> {
    // Default: first 4 bytes are [buttons, x, y, wheel]
    let mut buttons = data[0];
    let mut x = data[1] as i8;
    let mut y = data[2] as i8;
    let mut wheel = data.get(3).copied().unwrap_or(0) as i8;

    // Handle some common 8-byte variants safely (avoid panics)
    if data.len() >= 8 {
        // Variant A: [buttons, reserved, x_lo, x_hi, y_lo, y_hi, wheel, ...]
        if data[1] == 0 {
            let x_le = [data[2], data[3]];
            let y_le = [data[4], data[5]];
            x = i16::from_le_bytes(x_le) as i8;
            y = i16::from_le_bytes(y_le) as i8;
            wheel = data.get(6).copied().unwrap_or(0) as i8;
        }

        // Variant B: report ID present at byte 0, payload starts at byte 1
        else if data.len() >= 9 && data[0] != 0 {
            buttons = data[1];
            x = data[2] as i8;
            y = data[3] as i8;
            wheel = data.get(4).copied().unwrap_or(0) as i8;
        }
    }

    Some([buttons, x as u8, y as u8, wheel as u8])
}

fn build_ble_keyboard_report(data: &[u8]) -> Option<[u8; 8]> {
    // Strip the first byte for some keyboards (report ID)
    // Normalize raw data into an 8-byte report
    let payload = if data.len() == 9 && data[0] != 0 {
        &data[1..]
    } else {
        data
    };

    if payload.len() < 8 {
        return None;
    }

    // Modifier byte is a bitmask, so any 8-bit value is valid.
    if payload[1] != 0 {
        return None;
    }

    for &b in payload.iter().skip(2).take(6) {
        if b != 0 && !(0x04..=0x65).contains(&b) {
            return None;
        }
    }

    let mut report = [0u8; 8];
    report.copy_from_slice(&payload[0..8]);
    Some(report)
}

// === Combo HID Report Map ===
const COMBO_REPORT_MAP: &[u8] = &[
    // === Mouse section (Report ID 1) ===
    0x05, 0x01, // USAGE_PAGE (Generic Desktop)
    0x09, 0x02, // USAGE (Mouse)
    0xa1, 0x01, // COLLECTION (Application)
    0x85, 0x01, //   REPORT_ID (1)
    0x09, 0x01, //   USAGE (Pointer)
    0xa1, 0x00, //   COLLECTION (Physical)
    0x05, 0x09, //     USAGE_PAGE (Button)
    0x19, 0x01, //     USAGE_MINIMUM (Button 1)
    0x29, 0x03, //     USAGE_MAXIMUM (Button 3)
    0x15, 0x00, //     LOGICAL_MINIMUM (0)
    0x25, 0x01, //     LOGICAL_MAXIMUM (1)
    0x95, 0x03, //     REPORT_COUNT (3)
    0x75, 0x01, //     REPORT_SIZE (1)
    0x81, 0x02, //     INPUT (Data,Var,Abs)
    0x95, 0x01, //     REPORT_COUNT (1)
    0x75, 0x05, //     REPORT_SIZE (5)
    0x81, 0x03, //     INPUT (Cnst,Var,Abs)
    0x05, 0x01, //     USAGE_PAGE (Generic Desktop)
    0x09, 0x30, //     USAGE (X)
    0x09, 0x31, //     USAGE (Y)
    0x09, 0x38, //     USAGE (Wheel)
    0x15, 0x81, //     LOGICAL_MINIMUM (-127)
    0x25, 0x7f, //     LOGICAL_MAXIMUM (127)
    0x75, 0x08, //     REPORT_SIZE (8)
    0x95, 0x03, //     REPORT_COUNT (3)
    0x81, 0x06, //     INPUT (Data,Var,Rel)
    0xc0, //   END_COLLECTION
    0xc0, // END_COLLECTION
    // === Keyboard section (Report ID 2) ===
    0x05, 0x01, // USAGE_PAGE (Generic Desktop)
    0x09, 0x06, // USAGE (Keyboard)
    0xa1, 0x01, // COLLECTION (Application)
    0x85, 0x02, //   REPORT_ID (2)
    0x05, 0x07, //   USAGE_PAGE (Keyboard)
    0x19, 0xe0, //   USAGE_MINIMUM (Keyboard LeftControl)
    0x29, 0xe7, //   USAGE_MAXIMUM (Keyboard Right GUI)
    0x15, 0x00, //   LOGICAL_MINIMUM (0)
    0x25, 0x01, //   LOGICAL_MAXIMUM (1)
    0x75, 0x01, //   REPORT_SIZE (1)
    0x95, 0x08, //   REPORT_COUNT (8)
    0x81, 0x02, //   INPUT (Data,Var,Abs)
    0x95, 0x01, //   REPORT_COUNT (1)
    0x75, 0x08, //   REPORT_SIZE (8)
    0x81, 0x03, //   INPUT (Cnst,Var,Abs)
    0x95, 0x06, //   REPORT_COUNT (6)
    0x75, 0x08, //   REPORT_SIZE (8)
    0x19, 0x00, //   USAGE_MINIMUM (Reserved)
    0x29, 0x65, //   USAGE_MAXIMUM (Keyboard Application)
    0x15, 0x00, //   LOGICAL_MINIMUM (0)
    0x25, 0x65, //   LOGICAL_MAXIMUM (101)
    0x81, 0x00, //   INPUT (Data,Ary,Abs)
    0xc0, // END_COLLECTION
];

fn drain_all_hid_events(rx: &Receiver<HidDeviceEvent>, first_event: HidDeviceEvent) -> Vec<HidDeviceEvent> {
    let mut events = Vec::new();
    events.push(first_event);
    while let Ok(next_event) = rx.try_recv() {
        events.push(next_event);
    }
    events
}

fn process_hid_device_event(event: HidDeviceEvent, ble_manager: &BleHidManager) {
    let HidDeviceEvent::InputReport {
        len,
        data,
        device_type,
    } = event;
    let raw = &data[..len];
    match device_type {
        UsbHidDeviceType::Mouse => {
            if let Some(ble_mouse_buf) = build_ble_mouse_report(raw) {
                ble_manager.send_mouse_report(ble_mouse_buf);
                info!("Sent BLE mouse report: {:?}", ble_mouse_buf);
            } else {
                log::warn!("Failed to build BLE mouse report from USB raw data: {:?}", raw);
            }
        }
        UsbHidDeviceType::Keyboard => {
            if let Some(ble_kb_buf) = build_ble_keyboard_report(raw) {
                ble_manager.send_keyboard_report(ble_kb_buf);
                info!("Sent BLE keyboard report: {:?}", ble_kb_buf);
            } else {
                log::warn!("Failed to build BLE keyboard report from USB raw data: {:?}", raw);
            }
        }
        UsbHidDeviceType::Unknown => {
            log::warn!("Unknown USB HID report (len={}): {:?}", len, raw);
        }
    }
}

fn main() {
    // 1. Link ESP-IDF patches and initialize core
    esp_idf_sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();
    let _sysloop = esp_idf_svc::eventloop::EspSystemEventLoop::take().unwrap();

    // 2. Initialize BLE manager
    let ble_manager = BleHidManager::init(COMBO_REPORT_MAP);

    // 3. Create Rust inter-thread sync channel (MPSC)
    let (tx, rx): (Sender<HidDeviceEvent>, Receiver<HidDeviceEvent>) = channel();
    let (usb_ready_tx, usb_ready_rx) = channel();

    // 4. Start USB Host base service thread
    start_usb_host_task(usb_ready_tx);

    // Wait for USB Host installation to complete before launching HID Host driver
    info!("Waiting for USB Host to be ready...");
    let usb_ok = usb_ready_rx
        .recv_timeout(Duration::from_secs(3))
        .unwrap_or(false);
    if !usb_ok {
        error!("USB Host did not install successfully, HID Host will not start");
        return;
    }

    // 5. Start USB HID driver task (captures keyboard and mouse data and sends it to tx)
    start_hid_host_driver_task(tx);

    // ==================== 🔄 6. Main data forwarding loop ====================
    let mut last_conn_count = 0;

    loop {
        let current_conn_count = ble_manager.server.connected_count();
        if current_conn_count != last_conn_count {
            if current_conn_count > 0 {
                info!("BLE connected! Client count: {}", current_conn_count);
            } else {
                info!("BLE disconnected. Waiting for client...");
            }
            last_conn_count = current_conn_count;
        }

        if current_conn_count == 0 {
            // Reduce CPU usage and clear queued data when not connected
            thread::sleep(Duration::from_millis(50));
            while rx.try_recv().is_ok() {}
            continue;
        }

        match rx.recv_timeout(Duration::from_millis(2)) {
            Ok(event) => {
                let events = drain_all_hid_events(&rx, event);
                for event in events {
                    process_hid_device_event(event, &ble_manager);
                }
            }
            Err(_) => thread::sleep(Duration::from_millis(1)),
        }
    }
}
