use cloak_core::hardware_policy::{
    HW_CUSTODY_MODEL, HW_DISCLOSURE_SUMMARY, HardwarePolicyError, HardwareTransport,
    HardwareVendor, LEDGER_USB_VID, TREZOR_USB_VID, evaluate_hardware_policy,
    hardware_challenge_message, hardware_derivation_path, identify_usb_hardware_wallet,
    parse_semver,
};

#[test]
fn cloak_core_hardware_policy_blocks_ble_and_nano_s_before_semver() {
    assert_eq!(HW_CUSTODY_MODEL, "hardware_derived_software");
    assert!(HW_DISCLOSURE_SUMMARY.contains("NOT on-device 0zk signing"));
    assert!(HW_DISCLOSURE_SUMMARY.contains("independently verified on real hardware"));
    assert!(parse_semver("0.0.0").is_none());
    assert_eq!(parse_semver("v2.7.0"), Some((2, 7, 0)));
    assert_eq!(hardware_derivation_path(2), "m/44'/60'/0'/0/2");
    assert!(hardware_challenge_message(2).contains("Account: 2"));

    // Nano S EOL must fail with ModelBlocked even when firmware is missing/unverified.
    let eol = evaluate_hardware_policy(HardwareVendor::Ledger, "nano_s", HardwareTransport::UsbHid, None, None).unwrap_err();
    assert!(matches!(eol, HardwarePolicyError::ModelBlocked(_)));

    // Bluetooth must fail closed with TransportBlocked.
    let ble = evaluate_hardware_policy(HardwareVendor::Ledger, "nano_x", HardwareTransport::Bluetooth, Some("2.2.4"), Some("1.12.0")).unwrap_err();
    assert!(matches!(ble, HardwarePolicyError::TransportBlocked(_)));

    // Valid USB Ledger & Trezor pass.
    assert!(evaluate_hardware_policy(HardwareVendor::Ledger, "nano_x", HardwareTransport::UsbHid, Some("2.2.4"), Some("1.12.0")).is_ok());
    assert!(evaluate_hardware_policy(HardwareVendor::Trezor, "trezor_safe_5", HardwareTransport::UsbHid, Some("2.8.0"), None).is_ok());

    let (v, m, block) = identify_usb_hardware_wallet(LEDGER_USB_VID, 0x1011, Some("Ledger Nano S")).unwrap();
    assert_eq!((v, m), (HardwareVendor::Ledger, "nano_s"));
    assert!(block.is_some());

    let (tv, tm, tblock) = identify_usb_hardware_wallet(TREZOR_USB_VID, 0x53C1, Some("Trezor Safe 5")).unwrap();
    assert_eq!((tv, tm, tblock), (HardwareVendor::Trezor, "trezor_safe_5", None));
}
