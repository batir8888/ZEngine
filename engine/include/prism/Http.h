// Prism Engine — HTTP client (FR-NET-05): http/https through WinHTTP (system TLS, proxy settings), plus file:// URLs.
// Each request runs on its own worker thread; the game polls it. Scripts use PrismEngine.Networking.WebRequest.
#pragma once

#include <memory>

#include "prism/Core.h"

namespace prism {

struct HttpRequestSpec {
    std::string method = "GET", url;
    std::vector<std::pair<std::string, std::string>> headers;
    std::vector<uint8_t> body;
    int timeoutSeconds = 0;   // 0 = no limit beyond the system defaults
    bool followRedirects = true;
};

enum class HttpResultKind { InProgress = 0, Success = 1, ConnectionError = 2, ProtocolError = 3, DataProcessingError = 4 };

struct HttpResponse {
    HttpResultKind kind = HttpResultKind::InProgress;
    long status = 0;
    std::string error;
    std::vector<std::pair<std::string, std::string>> headers;
    std::vector<uint8_t> body;
};

class HttpClient {
public:
    static int Begin(HttpRequestSpec spec);                       // request id (> 0)
    // 0 running, 1 finished, -1 unknown id. Progress values are 0..1 (download -1 when the size is unknown).
    static int Poll(int id, float* downloadProgress = nullptr, float* uploadProgress = nullptr, uint64_t* downloadedBytes = nullptr);
    static std::shared_ptr<const HttpResponse> Result(int id);  // null while running
    static void Abort(int id);
    static void Release(int id);                                  // aborts if needed and forgets the request
    static HttpResponse Fetch(HttpRequestSpec spec);              // blocking convenience
    static int ActiveCount();
};

// Decodes PNG/JPEG/TGA/BMP/... bytes to RGBA8 (top row first). False when the data is not an image.
bool DecodeImage(const uint8_t* data, size_t size, int& width, int& height, std::vector<uint8_t>& rgba);

}  // namespace prism
