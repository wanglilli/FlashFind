import CoreServices
import Foundation

private final class BatchHandler {
  let send: ([String], Bool) -> Void
  init(_ send: @escaping ([String], Bool) -> Void) { self.send = send }
}

/// The FSEvents context owns the callback until the stream stops. Dispatch on
/// the main queue so subscriptions and all state changes use the same order.
final class Watch {
  private var stream: FSEventStreamRef?
  init?(_ root: String, send: @escaping ([String], Bool) -> Void) {
    let box = BatchHandler(send)
    var context = FSEventStreamContext(
      version: 0, info: Unmanaged.passUnretained(box).toOpaque(),
      retain: { p in
        _ = Unmanaged<BatchHandler>.fromOpaque(p!).retain()
        return p
      },
      release: { p in Unmanaged<BatchHandler>.fromOpaque(p!).release() }, copyDescription: nil)
    let options =
      kFSEventStreamCreateFlagFileEvents | kFSEventStreamCreateFlagWatchRoot
      | kFSEventStreamCreateFlagIgnoreSelf | kFSEventStreamCreateFlagNoDefer
    let cb: FSEventStreamCallback = { _, ctx, count, rawPaths, flags, _ in
      guard let ctx else { return }
      let sink = Unmanaged<BatchHandler>.fromOpaque(ctx).takeUnretainedValue()
      let paths = rawPaths.assumingMemoryBound(to: UnsafePointer<CChar>.self)
      var changed: [String] = []
      var reset = false
      let unreliable = UInt32(
        kFSEventStreamEventFlagMustScanSubDirs | kFSEventStreamEventFlagUserDropped
          | kFSEventStreamEventFlagKernelDropped | kFSEventStreamEventFlagRootChanged
          | kFSEventStreamEventFlagEventIdsWrapped)
      for i in 0..<count {
        if flags[i] & unreliable != 0 {
          reset = true
          break
        }
        let p = String(cString: paths[i])
        if flags[i] & UInt32(kFSEventStreamEventFlagItemIsDir) != 0 {
          if flags[i]
            & UInt32(
              kFSEventStreamEventFlagItemCreated | kFSEventStreamEventFlagItemRemoved
                | kFSEventStreamEventFlagItemRenamed) != 0
          {
            changed.append(p + "/")
          }
        } else {
          changed.append(p)
        }
        if changed.count > 4096 {
          reset = true
          break
        }
      }
      #if VERIFY
        print("event paths", changed.count, "reset", reset)
      #endif
      if reset || !changed.isEmpty { sink.send(changed, reset) }
    }
    let s = withExtendedLifetime(box) {
      FSEventStreamCreate(
        nil, cb, &context, [root] as CFArray, FSEventStreamEventId(kFSEventStreamEventIdSinceNow),
        0.18, FSEventStreamCreateFlags(options))
    }
    guard let s else { return nil }
    FSEventStreamSetDispatchQueue(s, .main)
    guard FSEventStreamStart(s) else {
      FSEventStreamInvalidate(s)
      FSEventStreamRelease(s)
      return nil
    }
    stream = s
  }
  deinit {
    if let s = stream {
      FSEventStreamStop(s)
      FSEventStreamInvalidate(s)
      FSEventStreamRelease(s)
    }
  }
}
