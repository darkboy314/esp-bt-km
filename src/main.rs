mod ble_hid;
mod usb_hid_host;
mod usb_host;

use log::{error, info};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::{thread, time::Duration};

use ble_hid::BleHidManager;
use usb_hid_host::{start_hid_host_driver_task, HidDeviceEvent};
use usb_host::start_usb_host_task;

// === 键鼠复合 HID Report Map ===
const COMBO_REPORT_MAP: &[u8] = &[
    // === 滑鼠部分 (Report ID 1) ===
    0x05, 0x01, 0x09, 0x02, 0xa1, 0x01, 0x09, 0x01, 0xa1, 0x00, 0x85, 0x01, 0x05, 0x09, 0x19, 0x01,
    0x29, 0x03, 0x15, 0x00, 0x25, 0x01, 0x95, 0x03, 0x75, 0x01, 0x81, 0x02, 0x95, 0x01, 0x75, 0x05,
    0x81, 0x03, 0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x09, 0x38, 0x15, 0x81, 0x25, 0x7f, 0x75, 0x08,
    0x95, 0x03, 0x81, 0x06, 0xc0, 0xc0, // === 鍵盤部分 (Report ID 2) ===
    0x05, 0x01, 0x09, 0x06, 0xa1, 0x01, 0x85, 0x02, 0x05, 0x07, 0x15, 0x00, 0x25, 0x65, 0x19, 0xe0,
    0x29, 0xe7, 0x75, 0x01, 0x95, 0x08, 0x81, 0x02, 0x95, 0x01, 0x75, 0x08, 0x81, 0x03, 0x95, 0x06,
    0x75, 0x08, 0x19, 0x00, 0x29, 0x65, 0x81, 0x00, 0xc0,
];

fn main() {
    // 1. 绑定 ESP-IDF 底层补丁与基础初始化
    esp_idf_sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();
    let _sysloop = esp_idf_svc::eventloop::EspSystemEventLoop::take().unwrap();

    // 2. 初始化蓝牙管理器
    let ble_manager = BleHidManager::init(COMBO_REPORT_MAP);

    // 3. 创建 Rust 线程间数据同步通道 (MPSC)
    let (tx, rx): (Sender<HidDeviceEvent>, Receiver<HidDeviceEvent>) = channel();
    let (usb_ready_tx, usb_ready_rx) = channel();

    // 4. 启动 USB Host 基础服务线程
    start_usb_host_task(usb_ready_tx);

    // 等待 USB Host 底层安装完成后，再拉起 HID Host 驱动
    info!("Waiting for USB Host to be ready...");
    let usb_ok = usb_ready_rx.recv_timeout(Duration::from_secs(3)).unwrap_or(false);
    if !usb_ok {
        error!("USB Host did not install successfully, HID Host will not start");
        return;
    }

    // 5. 启动 USB HID 驱动处理线程（负责捕获键鼠并往 tx 写数据）
    start_hid_host_driver_task(tx);

    // ==================== 🔄 6. 核心数据转发主循环 ====================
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

        // 检查是否有蓝牙中央设备（电脑）连接
        if current_conn_count > 0 {
            match rx.recv_timeout(Duration::from_millis(10)) {
                Ok(event) => match event {
                    HidDeviceEvent::Mouse(mouse_data) => {
                        let mut payload = [0u8; 5];
                        payload[0] = 1; // Mouse Report ID
                        payload[1..].copy_from_slice(&mouse_data);
                        ble_manager.mouse_report.lock().set_value(&payload);
                        ble_manager.mouse_report.lock().notify();
                    }
                    HidDeviceEvent::Keyboard(kb_data) => {
                        let mut payload = [0u8; 9];
                        payload[0] = 2; // Keyboard Report ID
                        payload[1..].copy_from_slice(&kb_data);
                        ble_manager.keyboard_report.lock().set_value(&payload);
                        ble_manager.keyboard_report.lock().notify();
                    }
                },
                Err(_) => {
                    thread::sleep(Duration::from_millis(1));
                }
            }
        } else {
            // 未连接时降低 CPU 消耗并清空缓存队列
            thread::sleep(Duration::from_millis(50));
            while rx.try_recv().is_ok() {}
        }
    }
}