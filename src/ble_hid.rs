use esp32_nimble::{
    enums::{AuthReq, SecurityIOCap},
    utilities::mutex::Mutex,
    BLEAdvertisementData, BLEDevice, BLEHIDDevice, BLEServer,
};
use std::sync::Arc;

pub struct BleHidManager {
    pub server: &'static mut BLEServer,
    pub mouse_report: Arc<Mutex<esp32_nimble::BLECharacteristic>>,
    pub keyboard_report: Arc<Mutex<esp32_nimble::BLECharacteristic>>,
}

impl BleHidManager {
    pub fn init(report_map: &'static [u8]) -> Self {
        // Obtain the BLE singleton and services
        let device = BLEDevice::take();

        // Set device name
        BLEDevice::set_device_name("ESP32-S3 Combo Forwarder").unwrap();

        let server = device.get_server();

        // Create and configure HID service
        let mut hid = BLEHIDDevice::new(server);
        hid.manufacturer("Rust-ESP32");
        hid.pnp(0x02, 0x0345, 0x578a, 0x0100);
        hid.hid_info(0x00, 0x01);
        hid.report_map(report_map);

        let mouse_report = hid.input_report(1);
        let keyboard_report = hid.input_report(2);
        let hid_service_uuid = hid.hid_service().lock().uuid();

        // Configure BLE security and pairing
        let security = device.security();
        security.set_auth(AuthReq::all());
        security.set_io_cap(SecurityIOCap::NoInputNoOutput);
        security.resolve_rpa();

        // Start advertising
        let advertising = device.get_advertising();
        let mut adv_lock = advertising.lock();
        let mut adv_data = BLEAdvertisementData::new();
        adv_data.name("ESP32-S3 Combo Forwarder");
        adv_data.appearance(0x03C0);
        adv_data.add_service_uuid(hid_service_uuid);
        adv_lock.set_data(&mut adv_data).unwrap();
        adv_lock.start().unwrap();
        drop(adv_lock);

        log::info!("BLE Advertising Started successfully.");

        Self {
            server,
            mouse_report,
            keyboard_report,
        }
    }

    pub fn send_mouse_report(&self, report: [u8; 4]) {
        let mut characteristic = self.mouse_report.lock();
        characteristic.set_value(&report);
        characteristic.notify();
    }

    pub fn send_keyboard_report(&self, report: [u8; 8]) {
        let mut characteristic = self.keyboard_report.lock();
        characteristic.set_value(&report);
        characteristic.notify();
    }
}
