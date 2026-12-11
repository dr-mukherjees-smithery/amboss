//! How a [`GattServerSpec`] crosses to a platform that builds the server
//! from flat arrays (Kotlin's `BleServer.openServer`): the service, then per
//! characteristic, in the spec's order — so its position is its index — its
//! UUID, its property bits and its fixed value.

use crate::GattServerSpec;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ServerLayout<'a> {
    pub service: &'a str,
    pub uuids: Vec<&'a str>,
    pub properties: Vec<i32>,
    pub values: Vec<Option<&'a [u8]>>,
}

impl<'a> ServerLayout<'a> {
    pub fn of(spec: &'a GattServerSpec) -> Self {
        let (uuids, (properties, values)) = spec
            .characteristics()
            .map(|(_, characteristic)| {
                (
                    characteristic.uuid(),
                    (
                        i32::from(characteristic.properties().bits()),
                        characteristic.value(),
                    ),
                )
            })
            .unzip();
        Self {
            service: spec.service(),
            uuids,
            properties,
            values,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CharacteristicProperties, CharacteristicSpec};

    const SERVICE: &str = "6E400001-B5A3-F393-E0A9-E50E24DCCA9E";
    const WRITTEN: &str = "6E400002-B5A3-F393-E0A9-E50E24DCCA9E";
    const FIXED: &str = "6E400003-B5A3-F393-E0A9-E50E24DCCA9E";
    const PUSHED: &str = "6E400004-B5A3-F393-E0A9-E50E24DCCA9E";

    // Scenario: a GattServerSpec reaches the platform in order, each
    // characteristic with its properties and value — the position Kotlin
    // reads is the index the app holds.
    #[test]
    fn a_spec_reaches_the_platform_in_order() {
        let (spec, written) = GattServerSpec::new(SERVICE)
            .unwrap()
            .with(
                CharacteristicSpec::new(
                    WRITTEN,
                    CharacteristicProperties::WRITE
                        | CharacteristicProperties::WRITE_WITHOUT_RESPONSE,
                )
                .unwrap(),
            )
            .unwrap();
        let (spec, fixed) = spec
            .with(CharacteristicSpec::fixed(FIXED, vec![0x0e, 0x01]).unwrap())
            .unwrap();
        let (spec, pushed) = spec
            .with(
                CharacteristicSpec::new(
                    PUSHED,
                    CharacteristicProperties::READ | CharacteristicProperties::INDICATE,
                )
                .unwrap(),
            )
            .unwrap();
        let layout = ServerLayout::of(&spec);
        assert_eq!(
            layout,
            ServerLayout {
                service: SERVICE,
                uuids: vec![WRITTEN, FIXED, PUSHED],
                properties: vec![0x0c, 0x02, 0x22],
                values: vec![None, Some(&[0x0e, 0x01][..]), None],
            }
        );
        assert_eq!(
            [written, fixed, pushed]
                .map(|index| layout.uuids.get(usize::from(index.get())).copied()),
            [Some(WRITTEN), Some(FIXED), Some(PUSHED)]
        );
    }
}
