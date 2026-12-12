import Foundation

/// IMD and POIDH choose their own routes and timeouts. Both disable redirects and URL loading system storage.
func publicWorkSession(_ configuration: URLSessionConfiguration) -> URLSession {
    final class NoRedirect: NSObject, URLSessionTaskDelegate, Sendable {
        func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                        newRequest request: URLRequest, completionHandler: @escaping @Sendable (URLRequest?) -> Void) {
            completionHandler(nil)
        }
    }
    configuration.httpCookieStorage = nil
    configuration.urlCredentialStorage = nil
    configuration.urlCache = nil
    return URLSession(configuration: configuration, delegate: NoRedirect(), delegateQueue: nil)
}
