//! UDisks2 D-Bus adapter for SMART storage health.
//!
//! Queries UDisks2 over D-Bus for drive SMART data.
//! Uses a trait abstraction for testability — production uses the real
//! D-Bus connection, tests use a mock implementation.

use std::time::{Duration, UNIX_EPOCH};

use crate::capability::{Capability, PermissionRequest, UnavailableReason};
use crate::diagnostics::smart::{
    SmartAttribute, SmartDrive, TemperatureCelsius, classify_assessment,
};

/// Raw drive properties as read from UDisks2.
/// This is the boundary type between D-Bus data and our domain model.
#[derive(Debug, Clone)]
pub struct UDisksDriveProperties {
    /// D-Bus object path.
    pub object_path: String,
    /// Drive model.
    pub model: String,
    /// Firmware revision.
    pub firmware: String,
    /// Serial number (internal only).
    pub serial: String,
    /// Whether the drive is removable.
    pub removable: bool,
    /// Whether SMART is supported.
    pub smart_supported: bool,
    /// Whether SMART is enabled.
    pub smart_enabled: bool,
    /// Overall SMART assessment (true = passed, None = unavailable).
    pub smart_overall_passed: Option<bool>,
    /// Temperature in Kelvin, if available.
    pub temperature_kelvin: Option<f64>,
    /// Power-on hours.
    pub power_on_hours: Option<u64>,
    /// Unix timestamp of last SMART update.
    pub smart_updated_unix: Option<u64>,
    /// SMART attributes as raw tuples: (id, name, value, worst, threshold, raw, pre_fail).
    pub attributes: Vec<RawSmartAttribute>,
}

/// Raw attribute data from UDisks2.
#[derive(Debug, Clone)]
pub struct RawSmartAttribute {
    pub id: u8,
    pub name: String,
    pub value: u64,
    pub worst: u64,
    pub threshold: u64,
    pub raw: u64,
    pub pre_fail: bool,
}

/// Trait abstraction over UDisks2 D-Bus access for testability.
pub trait UDisksClient: Send + Sync {
    /// Discover all drive object paths and their SMART properties.
    /// Returns an error string if D-Bus is unreachable.
    fn get_drives(&self) -> Result<Vec<UDisksDriveProperties>, UDisksError>;

    /// Request a SMART data refresh for a specific drive.
    /// May require elevated privileges.
    fn refresh_smart(&self, object_path: &str) -> Result<(), UDisksError>;
}

/// Errors from the UDisks2 adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UDisksError {
    /// D-Bus connection failed.
    ConnectionFailed(String),
    /// UDisks2 service not available.
    ServiceUnavailable(String),
    /// Permission denied for the requested operation.
    PermissionDenied(String),
    /// General D-Bus method call error.
    MethodCallFailed(String),
}

impl std::fmt::Display for UDisksError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ConnectionFailed(msg) => write!(f, "D-Bus connection failed: {msg}"),
            Self::ServiceUnavailable(msg) => write!(f, "UDisks2 service unavailable: {msg}"),
            Self::PermissionDenied(msg) => write!(f, "Permission denied: {msg}"),
            Self::MethodCallFailed(msg) => write!(f, "D-Bus method call failed: {msg}"),
        }
    }
}

impl std::error::Error for UDisksError {}

/// Critical ATA SMART attribute IDs that we extract.
/// These are the attributes most correlated with drive failure.
const CRITICAL_ATTRIBUTE_IDS: &[u8] = &[
    5,   // Reallocated Sectors Count
    10,  // Spin Retry Count
    184, // End-to-End Error
    187, // Reported Uncorrectable Errors
    188, // Command Timeout
    196, // Reallocation Event Count
    197, // Current Pending Sector Count
    198, // Offline Uncorrectable
    201, // Soft Read Error Rate
];

/// Map raw UDisks2 drive properties to our domain model.
pub fn map_drive(props: &UDisksDriveProperties) -> SmartDrive {
    let attributes: Vec<SmartAttribute> = props
        .attributes
        .iter()
        .filter(|a| {
            CRITICAL_ATTRIBUTE_IDS.contains(&a.id)
                || (a.pre_fail && a.threshold > 0 && a.value <= a.threshold)
        })
        .map(|a| SmartAttribute {
            id: a.id,
            name: a.name.clone(),
            value: a.value,
            worst: a.worst,
            threshold: a.threshold,
            raw: a.raw,
            pre_fail: a.pre_fail,
        })
        .collect();

    let sample_time = props
        .smart_updated_unix
        .filter(|&ts| ts > 0)
        .and_then(|ts| UNIX_EPOCH.checked_add(Duration::from_secs(ts)));

    let assessment = classify_assessment(
        props.smart_supported,
        props.smart_enabled,
        props.smart_overall_passed,
        &attributes,
        sample_time,
    );

    let temperature_celsius = props
        .temperature_kelvin
        .filter(|&k| k.is_finite() && k > 0.0)
        .map(TemperatureCelsius::from_kelvin);

    SmartDrive {
        object_path: props.object_path.clone(),
        model: props.model.clone(),
        firmware: props.firmware.clone(),
        serial: props.serial.clone(),
        removable: props.removable,
        assessment,
        temperature_celsius,
        power_on_hours: props.power_on_hours,
        attributes,
        sample_time,
        source: "UDisks2",
    }
}

/// Query all drives and return SMART health as a capability result.
pub fn query_smart_drives(client: &dyn UDisksClient) -> Capability<Vec<SmartDrive>> {
    match client.get_drives() {
        Ok(raw_drives) => {
            let drives: Vec<SmartDrive> = raw_drives.iter().map(map_drive).collect();
            Capability::Available(drives)
        }
        Err(UDisksError::ServiceUnavailable(msg)) => Capability::Unavailable(UnavailableReason {
            code: "udisks2-unavailable",
            message: msg,
            remediation: Some("Install and start the udisks2 service".into()),
        }),
        Err(UDisksError::PermissionDenied(msg)) => {
            Capability::PermissionRequired(PermissionRequest {
                action_id: "org.freedesktop.udisks2.ata-smart-update".into(),
                explanation: msg,
            })
        }
        Err(UDisksError::ConnectionFailed(msg)) => Capability::Unavailable(UnavailableReason {
            code: "dbus-connection-failed",
            message: msg,
            remediation: Some("Ensure the system D-Bus daemon is running".into()),
        }),
        Err(UDisksError::MethodCallFailed(msg)) => Capability::Unavailable(UnavailableReason {
            code: "udisks2-method-failed",
            message: msg,
            remediation: None,
        }),
    }
}

/// Request a SMART refresh for a specific drive, returning the capability state.
pub fn refresh_drive_smart(
    client: &dyn UDisksClient,
    object_path: &str,
) -> Result<(), UDisksError> {
    client.refresh_smart(object_path)
}

/// Real UDisks2 client using the system D-Bus ObjectManager.
pub struct RealUDisksClient;

impl RealUDisksClient {
    pub fn new() -> Self {
        Self
    }

    fn connection() -> Result<zbus::blocking::Connection, UDisksError> {
        zbus::blocking::Connection::system()
            .map_err(|error| UDisksError::ConnectionFailed(error.to_string()))
    }
}

impl Default for RealUDisksClient {
    fn default() -> Self {
        Self::new()
    }
}

impl UDisksClient for RealUDisksClient {
    fn get_drives(&self) -> Result<Vec<UDisksDriveProperties>, UDisksError> {
        const DRIVE_PREFIX: &str = "/org/freedesktop/UDisks2/drives/";

        let connection = Self::connection()?;
        let proxy = zbus::blocking::fdo::ObjectManagerProxy::builder(&connection)
            .destination("org.freedesktop.UDisks2")
            .map_err(|error| UDisksError::ServiceUnavailable(error.to_string()))?
            .path("/org/freedesktop/UDisks2")
            .map_err(|error| UDisksError::MethodCallFailed(error.to_string()))?
            .build()
            .map_err(|error| UDisksError::ServiceUnavailable(error.to_string()))?;
        let objects = proxy
            .get_managed_objects()
            .map_err(|error| UDisksError::MethodCallFailed(error.to_string()))?;

        let mut drives = Vec::new();
        for (path, interfaces) in objects {
            if !path.as_str().starts_with(DRIVE_PREFIX) {
                continue;
            }
            if let Some(drive_props) = extract_drive_properties(path.as_str(), &interfaces) {
                drives.push(drive_props);
            }
        }

        Ok(drives)
    }

    fn refresh_smart(&self, object_path: &str) -> Result<(), UDisksError> {
        use std::collections::HashMap;
        use zbus::zvariant::OwnedValue;

        const DRIVE_PREFIX: &str = "/org/freedesktop/UDisks2/drives/";
        if !object_path.starts_with(DRIVE_PREFIX)
            || object_path[DRIVE_PREFIX.len()..].is_empty()
            || !object_path[DRIVE_PREFIX.len()..]
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        {
            return Err(UDisksError::MethodCallFailed(
                "invalid UDisks2 drive object path".to_string(),
            ));
        }

        let connection = Self::connection()?;
        let options: HashMap<String, OwnedValue> = HashMap::new();
        connection
            .call_method(
                Some("org.freedesktop.UDisks2"),
                object_path,
                Some("org.freedesktop.UDisks2.Drive.Ata"),
                "SmartUpdate",
                &(options,),
            )
            .map_err(|error| {
                let message = error.to_string();
                if message.contains("NotAuthorized") || message.contains("AccessDenied") {
                    UDisksError::PermissionDenied(message)
                } else {
                    UDisksError::MethodCallFailed(message)
                }
            })?;
        Ok(())
    }
}

/// Extract drive and SMART properties from UDisks2 D-Bus interface maps.
///
/// Inspects both `org.freedesktop.UDisks2.Drive.Ata` and
/// `org.freedesktop.UDisks2.NVMe.Controller`, guarding against zero/invalid
/// temperatures (`<= 0.0 K`) and uninitialized timestamps (`0`).
fn extract_drive_properties(
    object_path: &str,
    interfaces: &std::collections::HashMap<
        zbus::names::OwnedInterfaceName,
        std::collections::HashMap<String, zbus::zvariant::OwnedValue>,
    >,
) -> Option<UDisksDriveProperties> {
    use std::collections::HashMap;
    use zbus::zvariant::OwnedValue;

    const DRIVE_INTERFACE: &str = "org.freedesktop.UDisks2.Drive";
    const ATA_INTERFACE: &str = "org.freedesktop.UDisks2.Drive.Ata";
    const NVME_INTERFACE: &str = "org.freedesktop.UDisks2.NVMe.Controller";

    fn interface_properties<'a>(
        interfaces: &'a HashMap<zbus::names::OwnedInterfaceName, HashMap<String, OwnedValue>>,
        name: &str,
    ) -> Option<&'a HashMap<String, OwnedValue>> {
        interfaces
            .iter()
            .find(|(interface, _)| interface.as_str() == name)
            .map(|(_, properties)| properties)
    }

    fn property<T>(properties: &HashMap<String, OwnedValue>, name: &str) -> Option<T>
    where
        T: TryFrom<OwnedValue>,
    {
        properties.get(name)?.try_clone().ok()?.try_into().ok()
    }

    fn property_kelvin(properties: &HashMap<String, OwnedValue>, name: &str) -> Option<f64> {
        let k = property::<f64>(properties, name)
            .or_else(|| property::<u16>(properties, name).map(f64::from))
            .or_else(|| property::<u32>(properties, name).map(f64::from))?;
        (k.is_finite() && k > 0.0).then_some(k)
    }

    let drive = interface_properties(interfaces, DRIVE_INTERFACE)?;
    let ata = interface_properties(interfaces, ATA_INTERFACE);
    let nvme = interface_properties(interfaces, NVME_INTERFACE);

    let mut attributes = Vec::new();

    let (
        smart_supported,
        smart_enabled,
        smart_overall_passed,
        temperature_kelvin,
        power_on_hours,
        smart_updated_unix,
    ) = if let Some(ata_props) = ata {
        let supported = property(ata_props, "SmartSupported").unwrap_or(false);
        let enabled = property(ata_props, "SmartEnabled").unwrap_or(false);
        let passed = property::<bool>(ata_props, "SmartFailing").map(|failing| !failing);
        let temp = property_kelvin(ata_props, "SmartTemperature");
        let poh = property::<u64>(ata_props, "SmartPowerOnSeconds").map(|seconds| seconds / 3600);
        let updated = property::<u64>(ata_props, "SmartUpdated").filter(|&ts| ts > 0);

        let failing_count = property::<i32>(ata_props, "SmartNumAttributesFailing")
            .and_then(|n| u64::try_from(n).ok())
            .or_else(|| property::<u64>(ata_props, "SmartNumAttributesFailing"))
            .unwrap_or(0);
        if failing_count > 0 {
            attributes.push(RawSmartAttribute {
                id: 0,
                name: "SMART Failing Attributes".to_string(),
                value: 0,
                worst: 0,
                threshold: 1,
                raw: failing_count,
                pre_fail: true,
            });
        }

        (supported, enabled, passed, temp, poh, updated)
    } else if let Some(nvme_props) = nvme {
        let temp = property_kelvin(nvme_props, "SmartTemperature");
        let poh = property::<u64>(nvme_props, "SmartPowerOnHours");
        let updated = property::<u64>(nvme_props, "SmartUpdated").filter(|&ts| ts > 0);
        let warnings: Vec<String> =
            property(nvme_props, "SmartCriticalWarning").unwrap_or_default();

        for warning in &warnings {
            attributes.push(RawSmartAttribute {
                id: 0,
                name: format!("NVMe Critical Warning: {warning}"),
                value: 0,
                worst: 0,
                threshold: 1,
                raw: 1,
                pre_fail: true,
            });
        }

        let has_smart_data = updated.is_some()
            || temp.is_some()
            || poh.is_some()
            || nvme_props.contains_key("SmartCriticalWarning");
        let passed = has_smart_data.then_some(true);

        (has_smart_data, has_smart_data, passed, temp, poh, updated)
    } else {
        (false, false, None, None, None, None)
    };

    Some(UDisksDriveProperties {
        object_path: object_path.to_string(),
        model: property(drive, "Model").unwrap_or_else(|| "Unknown drive".to_string()),
        firmware: property(drive, "Revision").unwrap_or_default(),
        serial: property(drive, "Serial").unwrap_or_default(),
        removable: property(drive, "Removable").unwrap_or(false),
        smart_supported,
        smart_enabled,
        smart_overall_passed,
        temperature_kelvin,
        power_on_hours,
        smart_updated_unix,
        attributes,
    })
}

/// Produce a human-readable unavailability reason for a removable drive.
pub fn removable_drive_note() -> &'static str {
    "SMART data is typically unavailable for removable drives"
}

/// Filter out removable drives from a SMART report if desired.
pub fn non_removable_drives(drives: &[SmartDrive]) -> Vec<&SmartDrive> {
    drives.iter().filter(|d| !d.removable).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diagnostics::smart::SmartAssessment;
    use std::time::SystemTime;

    /// Mock UDisks2 client for testing.
    struct MockUDisksClient {
        drives: Result<Vec<UDisksDriveProperties>, UDisksError>,
        refresh_result: Result<(), UDisksError>,
    }

    impl MockUDisksClient {
        fn with_drives(drives: Vec<UDisksDriveProperties>) -> Self {
            Self {
                drives: Ok(drives),
                refresh_result: Ok(()),
            }
        }

        fn with_error(error: UDisksError) -> Self {
            Self {
                drives: Err(error),
                refresh_result: Ok(()),
            }
        }

        fn with_refresh_error(mut self, error: UDisksError) -> Self {
            self.refresh_result = Err(error);
            self
        }
    }

    impl UDisksClient for MockUDisksClient {
        fn get_drives(&self) -> Result<Vec<UDisksDriveProperties>, UDisksError> {
            self.drives.clone()
        }

        fn refresh_smart(&self, _object_path: &str) -> Result<(), UDisksError> {
            self.refresh_result.clone()
        }
    }

    fn make_ata_drive() -> UDisksDriveProperties {
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        UDisksDriveProperties {
            object_path: "/org/freedesktop/UDisks2/drives/WDC_WD10EZEX".into(),
            model: "WDC WD10EZEX-00BN5A0".into(),
            firmware: "01.01A01".into(),
            serial: "WD-WMC4N0123456".into(),
            removable: false,
            smart_supported: true,
            smart_enabled: true,
            smart_overall_passed: Some(true),
            temperature_kelvin: Some(313.15), // 40°C
            power_on_hours: Some(12345),
            smart_updated_unix: Some(now_unix),
            attributes: vec![
                RawSmartAttribute {
                    id: 5,
                    name: "Reallocated_Sector_Ct".into(),
                    value: 100,
                    worst: 100,
                    threshold: 36,
                    raw: 0,
                    pre_fail: true,
                },
                RawSmartAttribute {
                    id: 197,
                    name: "Current_Pending_Sector".into(),
                    value: 100,
                    worst: 100,
                    threshold: 0,
                    raw: 0,
                    pre_fail: true,
                },
                RawSmartAttribute {
                    id: 9,
                    name: "Power_On_Hours".into(),
                    value: 80,
                    worst: 80,
                    threshold: 0,
                    raw: 12345,
                    pre_fail: false, // old-age, not pre-fail
                },
            ],
        }
    }

    fn make_nvme_drive() -> UDisksDriveProperties {
        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        UDisksDriveProperties {
            object_path: "/org/freedesktop/UDisks2/drives/Samsung_SSD_970".into(),
            model: "Samsung SSD 970 EVO Plus 1TB".into(),
            firmware: "2B2QEXM7".into(),
            serial: "S4EWNX0M123456".into(),
            removable: false,
            smart_supported: true,
            smart_enabled: true,
            smart_overall_passed: Some(true),
            temperature_kelvin: Some(308.15), // 35°C
            power_on_hours: Some(5678),
            smart_updated_unix: Some(now_unix),
            attributes: vec![],
        }
    }

    fn make_removable_drive() -> UDisksDriveProperties {
        UDisksDriveProperties {
            object_path: "/org/freedesktop/UDisks2/drives/USB_Flash".into(),
            model: "USB Flash Drive".into(),
            firmware: "1.00".into(),
            serial: "USB123".into(),
            removable: true,
            smart_supported: false,
            smart_enabled: false,
            smart_overall_passed: None,
            temperature_kelvin: None,
            power_on_hours: None,
            smart_updated_unix: None,
            attributes: vec![],
        }
    }

    #[test]
    fn map_ata_drive_healthy() {
        let props = make_ata_drive();
        let drive = map_drive(&props);

        assert_eq!(drive.model, "WDC WD10EZEX-00BN5A0");
        assert_eq!(drive.firmware, "01.01A01");
        assert_eq!(drive.serial, "WD-WMC4N0123456");
        assert!(!drive.removable);
        assert_eq!(drive.assessment, SmartAssessment::Passed);
        assert_eq!(drive.source, "UDisks2");
        assert_eq!(drive.power_on_hours, Some(12345));

        let temp = drive.temperature_celsius.unwrap();
        assert!((temp.value() - 40.0).abs() < 0.01);

        assert_eq!(drive.attributes.len(), 2);
        assert!(drive.attributes.iter().any(|a| a.id == 5));
        assert!(drive.attributes.iter().any(|a| a.id == 197));
    }

    #[test]
    fn map_nvme_drive_healthy() {
        let props = make_nvme_drive();
        let drive = map_drive(&props);

        assert_eq!(drive.model, "Samsung SSD 970 EVO Plus 1TB");
        assert_eq!(drive.assessment, SmartAssessment::Passed);
        assert!(drive.attributes.is_empty());

        let temp = drive.temperature_celsius.unwrap();
        assert!((temp.value() - 35.0).abs() < 0.01);
    }

    #[test]
    fn map_drive_with_failing_assessment() {
        let mut props = make_ata_drive();
        props.smart_overall_passed = Some(false);
        let drive = map_drive(&props);

        assert_eq!(drive.assessment, SmartAssessment::FailureReportedByDrive);
    }

    #[test]
    fn map_drive_with_critical_attribute_failing() {
        let mut props = make_ata_drive();
        props.attributes[0].value = 10;
        props.attributes[0].worst = 10;
        let drive = map_drive(&props);

        assert_eq!(drive.assessment, SmartAssessment::WarningReportedByDrive);
    }

    #[test]
    fn map_drive_stale_data() {
        let mut props = make_ata_drive();
        let old_time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            - (10 * 24 * 3600);
        props.smart_updated_unix = Some(old_time);
        let drive = map_drive(&props);

        assert_eq!(drive.assessment, SmartAssessment::DataStale);
    }

    #[test]
    fn map_removable_drive_unavailable() {
        let props = make_removable_drive();
        let drive = map_drive(&props);

        assert!(drive.removable);
        assert_eq!(drive.assessment, SmartAssessment::Unavailable);
        assert!(drive.temperature_celsius.is_none());
        assert!(drive.power_on_hours.is_none());
    }

    #[test]
    fn kelvin_conversion_in_mapping() {
        let mut props = make_ata_drive();
        props.temperature_kelvin = Some(273.15); // 0°C
        let drive = map_drive(&props);
        assert!((drive.temperature_celsius.unwrap().value()).abs() < 0.01);

        props.temperature_kelvin = Some(373.15); // 100°C
        let drive = map_drive(&props);
        assert!((drive.temperature_celsius.unwrap().value() - 100.0).abs() < 0.01);
    }

    #[test]
    fn query_returns_available_with_drives() {
        let client = MockUDisksClient::with_drives(vec![make_ata_drive(), make_nvme_drive()]);
        let result = query_smart_drives(&client);

        assert!(result.is_available());
        let drives = result.value().unwrap();
        assert_eq!(drives.len(), 2);
    }

    #[test]
    fn query_returns_unavailable_when_service_missing() {
        let client = MockUDisksClient::with_error(UDisksError::ServiceUnavailable(
            "UDisks2 not installed".into(),
        ));
        let result = query_smart_drives(&client);

        assert!(!result.is_available());
        let reason = result.reason().unwrap();
        assert_eq!(reason.code, "udisks2-unavailable");
        assert!(reason.remediation.is_some());
    }

    #[test]
    fn query_returns_permission_required() {
        let client = MockUDisksClient::with_error(UDisksError::PermissionDenied(
            "Need elevated privileges to read SMART data".into(),
        ));
        let result = query_smart_drives(&client);

        let perm = result.permission().unwrap();
        assert_eq!(perm.action_id, "org.freedesktop.udisks2.ata-smart-update");
    }

    #[test]
    fn refresh_returns_permission_error() {
        let client = MockUDisksClient::with_drives(vec![])
            .with_refresh_error(UDisksError::PermissionDenied("Not authorized".into()));

        let result = refresh_drive_smart(&client, "/org/freedesktop/UDisks2/drives/WDC");
        assert_eq!(
            result,
            Err(UDisksError::PermissionDenied("Not authorized".into()))
        );
    }

    #[test]
    fn refresh_succeeds() {
        let client = MockUDisksClient::with_drives(vec![]);
        let result = refresh_drive_smart(&client, "/org/freedesktop/UDisks2/drives/WDC");
        assert_eq!(result, Ok(()));
    }

    #[test]
    fn non_removable_drives_filters_correctly() {
        let client = MockUDisksClient::with_drives(vec![make_ata_drive(), make_removable_drive()]);
        let all_drives = client.get_drives().unwrap();
        let mapped: Vec<SmartDrive> = all_drives.iter().map(map_drive).collect();

        let filtered = non_removable_drives(&mapped);
        assert_eq!(filtered.len(), 1);
        assert!(!filtered[0].removable);
    }

    #[test]
    fn connection_failure_returns_unavailable() {
        let client = MockUDisksClient::with_error(UDisksError::ConnectionFailed(
            "Could not connect to system bus".into(),
        ));
        let result = query_smart_drives(&client);

        let reason = result.reason().unwrap();
        assert_eq!(reason.code, "dbus-connection-failed");
    }

    #[test]
    fn zero_temperature_and_zero_timestamp_are_guarded() {
        let mut props = make_ata_drive();
        props.temperature_kelvin = Some(0.0);
        props.smart_updated_unix = Some(0);
        let drive = map_drive(&props);

        assert!(
            drive.temperature_celsius.is_none(),
            "0.0 K must not be converted to -273.15 C"
        );
        assert!(
            drive.sample_time.is_none(),
            "epoch 0 must not be treated as a valid sample time"
        );
        assert_eq!(drive.assessment, SmartAssessment::Passed);
    }

    #[test]
    fn extract_nvme_controller_healthy_and_warning() {
        use std::collections::HashMap;
        use zbus::names::OwnedInterfaceName;
        use zbus::zvariant::{OwnedValue, Value};

        let now_unix = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();

        let mut drive_props = HashMap::new();
        drive_props.insert(
            "Model".to_string(),
            OwnedValue::from(zbus::zvariant::Str::from("Samsung NVMe 990 Pro")),
        );
        drive_props.insert(
            "Revision".to_string(),
            OwnedValue::from(zbus::zvariant::Str::from("1B2QJXD7")),
        );
        drive_props.insert("Removable".to_string(), OwnedValue::from(false));

        let mut nvme_props = HashMap::new();
        nvme_props.insert("SmartTemperature".to_string(), OwnedValue::from(315u16));
        nvme_props.insert("SmartPowerOnHours".to_string(), OwnedValue::from(420u64));
        nvme_props.insert("SmartUpdated".to_string(), OwnedValue::from(now_unix));
        nvme_props.insert(
            "SmartCriticalWarning".to_string(),
            OwnedValue::try_from(Value::from(Vec::<String>::new())).unwrap(),
        );

        let mut interfaces = HashMap::new();
        interfaces.insert(
            OwnedInterfaceName::try_from("org.freedesktop.UDisks2.Drive").unwrap(),
            drive_props,
        );
        interfaces.insert(
            OwnedInterfaceName::try_from("org.freedesktop.UDisks2.NVMe.Controller").unwrap(),
            nvme_props,
        );

        let props =
            extract_drive_properties("/org/freedesktop/UDisks2/drives/nvme0", &interfaces).unwrap();
        let drive = map_drive(&props);
        assert_eq!(drive.model, "Samsung NVMe 990 Pro");
        assert_eq!(drive.assessment, SmartAssessment::Passed);
        assert_eq!(drive.power_on_hours, Some(420));
        assert!((drive.temperature_celsius.unwrap().value() - 41.85).abs() < 0.01);

        // Now set SmartTemperature = 0, SmartUpdated = 0, and add a critical warning.
        let mut warn_nvme_props = HashMap::new();
        warn_nvme_props.insert("SmartTemperature".to_string(), OwnedValue::from(0u16));
        warn_nvme_props.insert("SmartUpdated".to_string(), OwnedValue::from(0u64));
        warn_nvme_props.insert(
            "SmartCriticalWarning".to_string(),
            OwnedValue::try_from(Value::from(vec!["spare".to_string()])).unwrap(),
        );
        interfaces.insert(
            OwnedInterfaceName::try_from("org.freedesktop.UDisks2.NVMe.Controller").unwrap(),
            warn_nvme_props,
        );

        let warn_props =
            extract_drive_properties("/org/freedesktop/UDisks2/drives/nvme0", &interfaces).unwrap();
        let warn_drive = map_drive(&warn_props);
        assert!(warn_drive.temperature_celsius.is_none());
        assert!(warn_drive.sample_time.is_none());
        assert_eq!(
            warn_drive.assessment,
            SmartAssessment::WarningReportedByDrive
        );
        assert_eq!(warn_drive.attributes.len(), 1);
        assert!(warn_drive.attributes[0].name.contains("spare"));
    }

    #[test]
    fn extract_ata_populates_warning_attributes_when_failing() {
        use std::collections::HashMap;
        use zbus::names::OwnedInterfaceName;
        use zbus::zvariant::OwnedValue;

        let mut drive_props = HashMap::new();
        drive_props.insert(
            "Model".to_string(),
            OwnedValue::from(zbus::zvariant::Str::from("WDC ATA")),
        );

        let mut ata_props = HashMap::new();
        ata_props.insert("SmartSupported".to_string(), OwnedValue::from(true));
        ata_props.insert("SmartEnabled".to_string(), OwnedValue::from(true));
        ata_props.insert("SmartFailing".to_string(), OwnedValue::from(false));
        ata_props.insert("SmartTemperature".to_string(), OwnedValue::from(0.0f64));
        ata_props.insert("SmartUpdated".to_string(), OwnedValue::from(0u64));
        ata_props.insert(
            "SmartNumAttributesFailing".to_string(),
            OwnedValue::from(2i32),
        );

        let mut interfaces = HashMap::new();
        interfaces.insert(
            OwnedInterfaceName::try_from("org.freedesktop.UDisks2.Drive").unwrap(),
            drive_props,
        );
        interfaces.insert(
            OwnedInterfaceName::try_from("org.freedesktop.UDisks2.Drive.Ata").unwrap(),
            ata_props,
        );

        let props =
            extract_drive_properties("/org/freedesktop/UDisks2/drives/ata0", &interfaces).unwrap();
        let drive = map_drive(&props);
        assert!(drive.temperature_celsius.is_none());
        assert!(drive.sample_time.is_none());
        assert_eq!(drive.assessment, SmartAssessment::WarningReportedByDrive);
        assert_eq!(drive.attributes.len(), 1);
        assert_eq!(drive.attributes[0].raw, 2);
    }
}
