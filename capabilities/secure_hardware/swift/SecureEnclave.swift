import Foundation
import Security

// P-256 keys in the Secure Enclave, addressed by an application tag. The
// private key never leaves the chip; public keys come back as uncompressed
// SEC1 (X9.63). On the simulator the key is a software keychain key.
//
// A key is usable from the first unlock after the phone started, locked or
// not (`AfterFirstUnlockThisDeviceOnly`), and asks for no user presence.
// Before that first unlock the keychain answers `errSecInteractionNotAllowed`
// – told to Rust as `lockedFailure`, never as a key that is not there.

/// The capability's typed failure 0 (Rust `key_names::LOCKED`): the keychain
/// cannot be read now – before the first unlock since the phone started, or,
/// for a key made before keys were usable after it, while the phone is locked.
let lockedFailure: Int32 = 0

/// Whether `error` is the keychain's "not now" rather than an answer.
private func isLocked(_ error: Error) -> Bool {
    let error = error as NSError
    return error.domain == NSOSStatusErrorDomain
        && error.code == Int(errSecInteractionNotAllowed)
}

/// Fails with `message` and what `error` says; a locked keychain as
/// `lockedFailure`.
private func keyFail(_ message: String, _ error: Error, _ err: AmbossErr) -> Int32 {
    let text = "\(message): \(error.localizedDescription)"
    return isLocked(error) ? ambossFailWith(lockedFailure, text, err) : ambossFail(text, err)
}

/// Refused where a key of `group`, the app's own, stands under `tag`: the
/// keychain would hold both.
@_cdecl("amboss_secure_hardware_generate_key_pair")
public func ambossSecureHardwareGenerateKeyPair(
    group: UnsafePointer<CChar>, tag: UnsafePointer<CChar>,
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    do {
        guard try !ownKeyStands(group: String(cString: group), tag: String(cString: tag)) else {
            return ambossFail("A key stands under the tag", err)
        }
        let priv = try generateKeyPair(tag: String(cString: tag))
        guard let pub = SecKeyCopyPublicKey(priv) else {
            return ambossFail("Failed to derive public key", err)
        }
        return ambossAnswer(try publicKeyData(from: pub), out, outLength, err)
    } catch {
        return keyFail("Key generation failed", error, err)
    }
}

/// Only reads; creating is the caller's choice.
@_cdecl("amboss_secure_hardware_public_key")
public func ambossSecureHardwarePublicKey(
    tag: UnsafePointer<CChar>, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    do {
        guard let priv = try privateKeyIfExists(tag: String(cString: tag)) else {
            return ambossNothing()
        }
        guard let pub = SecKeyCopyPublicKey(priv) else {
            return ambossFail("Failed to derive public key", err)
        }
        return ambossAnswer(try publicKeyData(from: pub), out, outLength, err)
    } catch {
        return keyFail("Failed to get public key", error, err)
    }
}

/// An ECDSA P-256 / SHA-256 signature, DER (X9.62) encoded; nothing where no
/// key is under the tag.
@_cdecl("amboss_secure_hardware_sign")
public func ambossSecureHardwareSign(
    tag: UnsafePointer<CChar>, payload: UnsafePointer<UInt8>, payloadLength: Int,
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let payloadData = Data(bytes: payload, count: payloadLength)
    do {
        guard let priv = try privateKeyIfExists(tag: String(cString: tag)) else {
            return ambossNothing()
        }
        var error: Unmanaged<CFError>?
        guard
            let signature = SecKeyCreateSignature(
                priv, .ecdsaSignatureMessageX962SHA256, payloadData as CFData, &error)
        else {
            throw (error?.takeRetainedValue() as Error?) ?? ambossError(errSecParam, "Signing failed")
        }
        return ambossAnswer(signature as Data, out, outLength, err)
    } catch {
        return keyFail("Signing failed", error, err)
    }
}

/// The raw ECDH secret with a peer's uncompressed SEC1 key; nothing where no
/// key is under the tag.
@_cdecl("amboss_secure_hardware_shared_secret")
public func ambossSecureHardwareSharedSecret(
    tag: UnsafePointer<CChar>, peer: UnsafePointer<UInt8>, peerLength: Int,
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let peerData = Data(bytes: peer, count: peerLength)
    do {
        guard let priv = try privateKeyIfExists(tag: String(cString: tag)) else {
            return ambossNothing()
        }
        let attributes: [String: Any] = [
            kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom,
            kSecAttrKeyClass as String: kSecAttrKeyClassPublic,
            kSecAttrKeySizeInBits as String: 256,
        ]
        var error: Unmanaged<CFError>?
        guard
            let peerKey = SecKeyCreateWithData(
                peerData as CFData, attributes as CFDictionary, &error)
        else {
            throw (error?.takeRetainedValue() as Error?) ?? ambossError(errSecParam, "Bad peer key")
        }
        guard
            let shared = SecKeyCopyKeyExchangeResult(
                priv, .ecdhKeyExchangeStandard, peerKey, [:] as CFDictionary, &error)
        else {
            throw (error?.takeRetainedValue() as Error?) ?? ambossError(errSecParam, "ECDH failed")
        }
        return ambossAnswer(shared as Data, out, outLength, err)
    } catch {
        return keyFail("Shared secret generation failed", error, err)
    }
}

/// A key that is not there counts as deleted.
@_cdecl("amboss_secure_hardware_delete_key")
public func ambossSecureHardwareDeleteKey(
    tag: UnsafePointer<CChar>, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let query: [String: Any] = [
        kSecClass as String: kSecClassKey,
        kSecAttrApplicationTag as String: Data(String(cString: tag).utf8),
    ]
    let status = SecItemDelete(query as CFDictionary)
    guard status == errSecSuccess || status == errSecItemNotFound else {
        return keyFail("Key deletion failed", ambossError(status, "Delete failed"), err)
    }
    return ambossAnswer(true, out, outLength, err)
}

// The app's own keys: those of the access group the keychain puts an item of
// the app in when none is named. A group it shares with another app is not
// its own, though a query without a group reaches it.

/// The app's own access group, asked of an item made for the question under
/// the service `probe` – and deleted, with any an earlier question left.
@_cdecl("amboss_secure_hardware_own_access_group")
public func ambossSecureHardwareOwnAccessGroup(
    probe: UnsafePointer<CChar>, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let service: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: String(cString: probe),
    ]
    let item = service.merging([
        kSecAttrAccount as String: UUID().uuidString,
        kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        kSecReturnAttributes as String: true,
    ]) { own, _ in own }
    var made: CFTypeRef?
    let status = SecItemAdd(item as CFDictionary, &made)
    SecItemDelete(service as CFDictionary)
    guard status == errSecSuccess, let attributes = made as? [String: Any],
        let group = attributes[kSecAttrAccessGroup as String] as? String
    else {
        return keyFail(
            "The app's access group is not told", ambossError(status, "Add failed"), err)
    }
    return ambossAnswer(group, out, outLength, err)
}

/// The tags of the private P-256 keys of `group` that begin with `prefix`,
/// each ended by a zero byte.
@_cdecl("amboss_secure_hardware_own_tags")
public func ambossSecureHardwareOwnTags(
    group: UnsafePointer<CChar>, prefix: UnsafePointer<CChar>,
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let query = ownKeys(of: String(cString: group)).merging([
        kSecReturnAttributes as String: true,
        kSecMatchLimit as String: kSecMatchLimitAll,
    ]) { own, _ in own }
    var found: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &found)
    if status == errSecItemNotFound { return ambossAnswer(Data(), out, outLength, err) }
    guard status == errSecSuccess, let keys = found as? [[String: Any]] else {
        return keyFail("The keys are not listed", ambossError(status, "No list"), err)
    }
    let tags = keys.compactMap { $0[kSecAttrApplicationTag as String] as? Data }
    return ambossAnswer(
        listed(tags, beginningWith: String(cString: prefix)), out, outLength, err)
}

/// Whether a key of `group` is under the tag.
@_cdecl("amboss_secure_hardware_own_key_stands")
public func ambossSecureHardwareOwnKeyStands(
    group: UnsafePointer<CChar>, tag: UnsafePointer<CChar>,
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    do {
        let stands = try ownKeyStands(group: String(cString: group), tag: String(cString: tag))
        return ambossAnswer(stands, out, outLength, err)
    } catch {
        return keyFail("Failed to look for a key", error, err)
    }
}

/// A key that is not there counts as deleted.
@_cdecl("amboss_secure_hardware_delete_own_key")
public func ambossSecureHardwareDeleteOwnKey(
    group: UnsafePointer<CChar>, tag: UnsafePointer<CChar>,
    out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    var query = ownKeys(of: String(cString: group))
    query[kSecAttrApplicationTag as String] = Data(String(cString: tag).utf8)
    let status = SecItemDelete(query as CFDictionary)
    guard status == errSecSuccess || status == errSecItemNotFound else {
        return keyFail("Key deletion failed", ambossError(status, "Delete failed"), err)
    }
    return ambossAnswer(true, out, outLength, err)
}

/// The private P-256 keys of `group`, as `generateKeyPair` makes them.
private func ownKeys(of group: String) -> [String: Any] {
    [
        kSecClass as String: kSecClassKey,
        kSecAttrKeyClass as String: kSecAttrKeyClassPrivate,
        kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom,
        kSecAttrAccessGroup as String: group,
    ]
}

private func ownKeyStands(group: String, tag: String) throws -> Bool {
    var query = ownKeys(of: group)
    query[kSecAttrApplicationTag as String] = Data(tag.utf8)
    let status = SecItemCopyMatching(query as CFDictionary, nil)
    if status == errSecItemNotFound { return false }
    guard status == errSecSuccess else { throw ambossError(status, "Keychain error") }
    return true
}

/// Whether a key can be made in the Secure Enclave: a throwaway key is
/// made and asked whether it signs.
@_cdecl("amboss_secure_hardware_is_available")
public func ambossSecureHardwareIsAvailable(out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr) -> Int32 {
    let attributes: [String: Any] = [
        kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom,
        kSecAttrKeySizeInBits as String: 256,
        kSecAttrTokenID as String: kSecAttrTokenIDSecureEnclave,
        kSecPrivateKeyAttrs as String: [kSecAttrIsPermanent as String: false],
    ]
    var error: Unmanaged<CFError>?
    guard let key = SecKeyCreateRandomKey(attributes as CFDictionary, &error) else {
        let message =
            error?.takeRetainedValue().localizedDescription ?? "Secure Enclave not available"
        return ambossFail(message, err)
    }
    return ambossAnswer(
        SecKeyIsAlgorithmSupported(key, .sign, .ecdsaSignatureMessageX962SHA256), out, outLength, err)
}

private func generateKeyPair(tag: String) throws -> SecKey {
    var accessError: Unmanaged<CFError>?
    guard
        let access = SecAccessControlCreateWithFlags(
            kCFAllocatorDefault, kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
            [.privateKeyUsage], &accessError)
    else {
        throw (accessError?.takeRetainedValue() as Error?)
            ?? ambossError(errSecParam, "Access control failed")
    }
    var parameters: [String: Any] = [
        kSecAttrKeyType as String: kSecAttrKeyTypeECSECPrimeRandom,
        kSecAttrKeySizeInBits as String: 256,
        kSecPrivateKeyAttrs as String: [
            kSecAttrIsPermanent as String: true,
            kSecAttrApplicationTag as String: Data(tag.utf8),
            kSecAttrAccessControl as String: access,
        ],
    ]
    #if !targetEnvironment(simulator)
        parameters[kSecAttrTokenID as String] = kSecAttrTokenIDSecureEnclave
    #endif
    var error: Unmanaged<CFError>?
    guard let priv = SecKeyCreateRandomKey(parameters as CFDictionary, &error) else {
        throw (error?.takeRetainedValue() as Error?)
            ?? ambossError(errSecParam, "Key generation failed")
    }
    guard SecKeyCopyPublicKey(priv) != nil else {
        throw ambossError(errSecIO, "No public key")
    }
    return priv
}

private func privateKeyIfExists(tag: String) throws -> SecKey? {
    let query: [String: Any] = [
        kSecClass as String: kSecClassKey,
        kSecAttrApplicationTag as String: Data(tag.utf8),
        kSecAttrKeyClass as String: kSecAttrKeyClassPrivate,
        kSecReturnRef as String: true,
        kSecMatchLimit as String: kSecMatchLimitOne,
    ]
    var item: CFTypeRef?
    let status = SecItemCopyMatching(query as CFDictionary, &item)
    if status == errSecItemNotFound { return nil }
    guard status == errSecSuccess, let found = item, CFGetTypeID(found) == SecKeyGetTypeID()
    else {
        throw ambossError(status, "Keychain error")
    }
    return (found as! SecKey)
}

private func publicKeyData(from publicKey: SecKey) throws -> Data {
    var error: Unmanaged<CFError>?
    guard let data = SecKeyCopyExternalRepresentation(publicKey, &error) else {
        throw (error?.takeRetainedValue() as Error?) ?? ambossError(errSecIO, "No key data")
    }
    return data as Data
}

private func ambossError(_ status: OSStatus, _ fallback: String) -> NSError {
    NSError(
        domain: NSOSStatusErrorDomain, code: Int(status),
        userInfo: [NSLocalizedDescriptionKey: SecCopyErrorMessageString(status, nil) ?? fallback])
}
