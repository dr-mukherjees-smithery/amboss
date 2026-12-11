import Foundation
import StoreKit
import UIKit

// The store on iOS and Mac Catalyst, StoreKit 2, behind `amboss_store_*`
// (`src/apple.rs`): synchronous – Rust calls each entry on a worker thread
// of its own and waits while StoreKit's async work runs in a task; an entry
// called on the main thread fails at once instead of deadlocking (a purchase
// needs the main actor). Product ids cross as UTF-8 text, a set of them one
// per line; a purchase's outcome as one byte. The first call starts the
// watch over `Transaction.updates`, which reports to Rust whenever what the
// user owns may have changed.

/// The typed failure `src/apple.rs` reads; every other failure is the
/// store's own (`ambossFail`).
private let unavailableCode: Int32 = 0

/// A purchase's outcome, as `src/wire.rs` reads it.
private let purchasedByte: UInt8 = 0
private let pendingByte: UInt8 = 1
private let cancelledByte: UInt8 = 2

@_silgen_name("amboss_store_report_entitlements_changed")
private func reportEntitlementsChanged()

private enum StoreFailure: Error {
    case unavailable(String)
    case failed(String)

    func report(_ err: AmbossErr) -> Int32 {
        switch self {
        case .unavailable(let reason): return ambossFailWith(unavailableCode, reason, err)
        case .failed(let reason): return ambossFail(reason, err)
        }
    }

    /// What StoreKit threw: a store that cannot sell here is unavailable,
    /// anything else (the network, the store's own error) a failure.
    static func of(_ error: Error) -> StoreFailure {
        if let storeKit = error as? StoreKitError {
            switch storeKit {
            case .notAvailableInStorefront, .notEntitled, .unsupported:
                return .unavailable(storeKit.localizedDescription)
            default:
                return .failed(storeKit.localizedDescription)
            }
        }
        if let purchase = error as? Product.PurchaseError {
            switch purchase {
            case .productUnavailable, .purchaseNotAllowed:
                return .unavailable(purchase.localizedDescription)
            default:
                return .failed(purchase.localizedDescription)
            }
        }
        return .failed(error.localizedDescription)
    }
}

/// The task's answer, read by the waiting thread once the task signalled.
private final class Answer<Value: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var result: Result<Value, StoreFailure>?

    func set(_ answer: Result<Value, StoreFailure>) {
        lock.lock()
        result = answer
        lock.unlock()
    }

    func get() -> Result<Value, StoreFailure> {
        lock.lock()
        defer { lock.unlock() }
        return result ?? .failure(.failed("the store's task ended without an answer"))
    }
}

/// Runs `work` in a task and blocks the calling thread until it answered.
private func waitFor<Value: Sendable>(
    _ work: @escaping @Sendable () async -> Result<Value, StoreFailure>
) -> Result<Value, StoreFailure> {
    if Thread.isMainThread {
        return .failure(.failed("the store is asked on the main thread; ask from a worker thread"))
    }
    UpdatesWatch.shared.start()
    let answer = Answer<Value>()
    let done = DispatchSemaphore(value: 0)
    Task.detached {
        answer.set(await work())
        done.signal()
    }
    done.wait()
    return answer.get()
}

/// The watch over `Transaction.updates` — a purchase completed outside the
/// app's call (Ask to Buy approved, a payment confirmed later, a purchase on
/// another device), a refund: each verified one finished, each reported to
/// Rust. Started once, by the first call, and kept for the process.
private final class UpdatesWatch: @unchecked Sendable {
    static let shared = UpdatesWatch()

    private let lock = NSLock()
    private var watch: Task<Void, Never>?

    func start() {
        lock.lock()
        defer { lock.unlock() }
        guard watch == nil else { return }
        watch = Task.detached(priority: .background) {
            for await update in Transaction.updates {
                guard case .verified(let transaction) = update else { continue }
                await transaction.finish()
                reportEntitlementsChanged()
            }
        }
    }
}

/// The products the user owns now: verified, not revoked.
private func ownedProducts() async -> [String] {
    var owned: [String] = []
    for await entitlement in Transaction.currentEntitlements {
        if case .verified(let transaction) = entitlement, transaction.revocationDate == nil {
            owned.append(transaction.productID)
        }
    }
    return owned
}

private func product(_ id: String) async -> Result<Product, StoreFailure> {
    do {
        guard let product = try await Product.products(for: [id]).first else {
            return .failure(.unavailable("the store does not offer \(id)"))
        }
        return .success(product)
    } catch {
        return .failure(StoreFailure.of(error))
    }
}

/// Buys on the main actor, StoreKit's purchase confirmed in the scene the
/// user sees (iOS 17 and Mac Catalyst 17 on); without a scene in the
/// foreground, or before iOS 17, StoreKit picks the app's own.
@MainActor
private func buy(_ product: Product) async -> Result<UInt8, StoreFailure> {
    do {
        let result: Product.PurchaseResult
        if #available(iOS 17.0, *), let scene = foregroundScene() {
            result = try await product.purchase(confirmIn: scene)
        } else {
            result = try await product.purchase()
        }
        switch result {
        case .success(.verified(let transaction)):
            await transaction.finish()
            return .success(purchasedByte)
        case .success(.unverified(_, let error)):
            return .failure(.failed("the purchase did not verify: \(error.localizedDescription)"))
        case .pending:
            return .success(pendingByte)
        case .userCancelled:
            return .success(cancelledByte)
        @unknown default:
            return .failure(.failed("the store answered a purchase result this build does not know"))
        }
    } catch StoreKitError.userCancelled {
        return .success(cancelledByte)
    } catch {
        return .failure(StoreFailure.of(error))
    }
}

/// The window scene the user sees: the active one, else one in the
/// foreground.
@MainActor
private func foregroundScene() -> UIWindowScene? {
    let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
    return scenes.first { $0.activationState == .foregroundActive }
        ?? scenes.first { $0.activationState == .foregroundInactive }
}

private func lines(_ ids: [String]) -> String {
    ids.joined(separator: "\n")
}

/// The products the user owns now, one per line.
@_cdecl("amboss_store_entitlements")
public func ambossStoreEntitlements(out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr)
    -> Int32
{
    switch waitFor({ .success(await ownedProducts()) }) {
    case .success(let owned): return ambossAnswer(lines(owned), out, outLength, err)
    case .failure(let failure): return failure.report(err)
    }
}

/// The product's price in the user's storefront, formatted for display.
@_cdecl("amboss_store_offer")
public func ambossStoreOffer(
    product id: UnsafePointer<CChar>, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let id = String(cString: id)
    switch waitFor({ await product(id).map(\.displayPrice) }) {
    case .success(let price): return ambossAnswer(price, out, outLength, err)
    case .failure(let failure): return failure.report(err)
    }
}

/// Buys the product; answers once the user decided, one byte: purchased,
/// pending or cancelled.
@_cdecl("amboss_store_purchase")
public func ambossStorePurchase(
    product id: UnsafePointer<CChar>, out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr
) -> Int32 {
    let id = String(cString: id)
    let outcome = waitFor { () async -> Result<UInt8, StoreFailure> in
        switch await product(id) {
        case .success(let product): return await buy(product)
        case .failure(let failure): return .failure(failure)
        }
    }
    switch outcome {
    case .success(let byte): return ambossAnswer(Data([byte]), out, outLength, err)
    case .failure(let failure): return failure.report(err)
    }
}

/// Syncs the user's purchases with the store (it may ask the user to sign
/// in), then answers the products they own, one per line. A declined
/// sign-in answers what the device knows.
@_cdecl("amboss_store_restore")
public func ambossStoreRestore(out: AmbossOut, outLength: AmbossOutLength, err: AmbossErr)
    -> Int32
{
    let restored = waitFor { () async -> Result<[String], StoreFailure> in
        do {
            try await AppStore.sync()
        } catch StoreKitError.userCancelled {
        } catch {
            return .failure(StoreFailure.of(error))
        }
        return .success(await ownedProducts())
    }
    switch restored {
    case .success(let owned): return ambossAnswer(lines(owned), out, outLength, err)
    case .failure(let failure): return failure.report(err)
    }
}
