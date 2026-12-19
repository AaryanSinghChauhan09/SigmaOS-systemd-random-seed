// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]

use systemd_random_seed::validate_seed;

#[test]
fn validate_seed_rejects_empty_and_accepts_full_seed() {
    // Arrange & Act & Assert
    assert!(validate_seed(&[]).is_err());
    assert!(validate_seed(&vec![0x42u8; 512]).is_ok());
}
