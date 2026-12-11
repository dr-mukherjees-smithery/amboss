//! The nearby service as a GATT server the generic layer opens
//! ([`GattServerSpec`]), in the order the phones always built it: the
//! inbox (written), the identity (a fixed value), the caller (written),
//! the outbox (read and indicated). The spec hands out a
//! [`CharacteristicIndex`] per characteristic; this layout says which
//! index means what ([`WriteKind`], [`ReadKind`]).

use amboss_ble::{
    BleConfigError, CharacteristicIndex, CharacteristicProperties, CharacteristicSpec,
    GattServerSpec,
};

use crate::NearbyConfig;

/// The writable characteristics of the nearby service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum WriteKind {
    /// Frame fragments (header byte + a slice of one frame).
    Inbox,
    /// A connector's identity: who connects, whose outbox it reads.
    Caller,
}

/// The readable characteristics of the nearby service.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReadKind {
    /// The fixed identity value: the channel version, then the payload.
    Identity,
    /// The next outbox chunk.
    Outbox,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NearbyGatt {
    spec: GattServerSpec,
    inbox: CharacteristicIndex,
    identity: CharacteristicIndex,
    caller: CharacteristicIndex,
    outbox: CharacteristicIndex,
    channel_version: u8,
}

impl NearbyGatt {
    /// The nearby service of `config` serving the channel version and
    /// `identity_payload` on its identity characteristic.
    ///
    /// # Errors
    /// A UUID that is none, a characteristic twice, an identity past GATT's
    /// value limit.
    pub fn try_new(config: &NearbyConfig, identity_payload: &[u8]) -> Result<Self, BleConfigError> {
        let (spec, inbox) = GattServerSpec::new(&config.service)?.with(CharacteristicSpec::new(
            &config.inbox,
            CharacteristicProperties::WRITE | CharacteristicProperties::WRITE_WITHOUT_RESPONSE,
        )?)?;
        let served: Vec<u8> = std::iter::once(config.channel_version)
            .chain(identity_payload.iter().copied())
            .collect();
        let (spec, identity) = spec.with(CharacteristicSpec::fixed(&config.identity, served)?)?;
        let (spec, caller) = spec.with(CharacteristicSpec::new(
            &config.caller,
            CharacteristicProperties::WRITE,
        )?)?;
        let (spec, outbox) = spec.with(CharacteristicSpec::new(
            &config.outbox,
            CharacteristicProperties::READ | CharacteristicProperties::INDICATE,
        )?)?;
        Ok(Self {
            spec,
            inbox,
            identity,
            caller,
            outbox,
            channel_version: config.channel_version,
        })
    }

    pub fn spec(&self) -> &GattServerSpec {
        &self.spec
    }

    /// The byte every identity value leads with.
    pub fn channel_version(&self) -> u8 {
        self.channel_version
    }

    /// What a write to `characteristic` is; none for one that takes no
    /// writes.
    pub fn write_kind(&self, characteristic: CharacteristicIndex) -> Option<WriteKind> {
        if characteristic == self.inbox {
            Some(WriteKind::Inbox)
        } else if characteristic == self.caller {
            Some(WriteKind::Caller)
        } else {
            None
        }
    }

    pub fn writes(&self, kind: WriteKind) -> CharacteristicIndex {
        match kind {
            WriteKind::Inbox => self.inbox,
            WriteKind::Caller => self.caller,
        }
    }

    pub fn reads(&self, kind: ReadKind) -> CharacteristicIndex {
        match kind {
            ReadKind::Identity => self.identity,
            ReadKind::Outbox => self.outbox,
        }
    }

    pub fn is_outbox(&self, characteristic: CharacteristicIndex) -> bool {
        characteristic == self.outbox
    }
}

#[cfg(test)]
pub(crate) mod fixture {
    use crate::{NearbyConfig, TagRanges};

    // Example values, as an app pins them.
    pub const SERVICE: &str = "293cd82c-c5aa-5eb3-bdb1-76a139360bff";
    pub const INBOX: &str = "a61d3c79-6a80-5895-849d-0060f1c870ab";
    pub const IDENTITY: &str = "decd90dc-4acc-5206-bb84-3d142a16f80d";
    pub const CALLER: &str = "D9572A3D-7CD2-4CF0-91E5-C067144F8C75";
    pub const OUTBOX: &str = "818C5006-32BF-4B83-ABFD-205E44BAC989";
    pub const VERSION: u8 = 1;

    pub fn ranges() -> TagRanges {
        TagRanges {
            rank_min: 0x3000,
            rank_max: 0xEFFF,
            owe_min: 0xF000,
            owe_max: 0xFBFF,
            max_owe_tags: 3,
        }
    }

    pub fn config() -> NearbyConfig {
        NearbyConfig {
            service: SERVICE.to_string(),
            inbox: INBOX.to_string(),
            identity: IDENTITY.to_string(),
            caller: CALLER.to_string(),
            outbox: OUTBOX.to_string(),
            tag_ranges: ranges(),
            channel_version: VERSION,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::{CALLER, IDENTITY, INBOX, OUTBOX, SERVICE, VERSION, config};
    use super::*;

    fn nearby(identity_payload: &[u8]) -> NearbyGatt {
        NearbyGatt::try_new(&config(), identity_payload).unwrap()
    }

    // Scenario: the GATT server the channel opens serves inbox, identity,
    // caller and outbox under the configured UUIDs, in the order the phones
    // always built it — the inbox written with and without response, the
    // identity a fixed value led by the channel version, the caller
    // written, the outbox read and indicated.
    #[test]
    fn the_nearby_server_serves_its_four_characteristics_in_order() {
        let gatt = nearby(&[0xab, 0x01]);
        let served: Vec<_> = gatt
            .spec()
            .characteristics()
            .map(|(_, c)| (c.uuid(), c.properties().bits(), c.value()))
            .collect();
        assert_eq!(
            served,
            vec![
                (INBOX, 0x08 | 0x04, None),
                (IDENTITY, 0x02, Some(&[VERSION, 0xab, 0x01][..])),
                (CALLER, 0x08, None),
                (OUTBOX, 0x02 | 0x20, None),
            ]
        );
        assert_eq!(gatt.spec().service(), SERVICE);
        assert_eq!(gatt.channel_version(), VERSION);
    }

    // Scenario: a write reaches the server as what its characteristic
    // means — inbox fragments, a caller's identity; the identity and the
    // outbox take none.
    #[test]
    fn each_index_means_its_characteristic() {
        let gatt = nearby(&[]);
        assert_eq!(
            gatt.write_kind(gatt.writes(WriteKind::Inbox)),
            Some(WriteKind::Inbox)
        );
        assert_eq!(
            gatt.write_kind(gatt.writes(WriteKind::Caller)),
            Some(WriteKind::Caller)
        );
        assert_eq!(gatt.write_kind(gatt.reads(ReadKind::Identity)), None);
        assert_eq!(gatt.write_kind(gatt.reads(ReadKind::Outbox)), None);
        assert!(gatt.is_outbox(gatt.reads(ReadKind::Outbox)));
        assert!(!gatt.is_outbox(gatt.writes(WriteKind::Caller)));
    }
}
