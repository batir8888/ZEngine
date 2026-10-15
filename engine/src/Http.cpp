#include "prism/Http.h"

#ifdef _WIN32
#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <winhttp.h>
#endif

#include <atomic>
#include <mutex>
#include <thread>
#include <unordered_map>

#include <stb/stb_image.h>

#include "prism/Os.h"

#ifdef _WIN32
#pragma comment(lib, "winhttp.lib")
#endif

namespace prism {

namespace {

#ifdef _WIN32
void CloseNative(void* handle) { WinHttpCloseHandle((HINTERNET)handle); }
#else
void CloseNative(void*) {}   // libcurl transfers are aborted from the progress callback
#endif

struct Request {
    HttpRequestSpec spec;
    std::shared_ptr<HttpResponse> response = std::make_shared<HttpResponse>();
    std::atomic<bool> done{false}, aborted{false};
    std::atomic<float> down{-1.0f}, up{0.0f};
    std::atomic<uint64_t> received{0};
    std::mutex handleMutex;
    void* handle = nullptr;       // the WinHTTP request (HINTERNET) while it runs (closed to abort)
    std::thread worker;
};

std::mutex g_mutex;
// Requests never released (e.g. a script dropped its request) still own a joinable worker at process exit:
// abort them and let the workers finish detached (each keeps its Request alive) instead of std::terminate.
struct RequestTable : std::unordered_map<int, std::shared_ptr<Request>> {
    ~RequestTable() {
        for (auto& [id, r] : *this) {
            r->aborted = true;
            {
                std::lock_guard lock(r->handleMutex);
                if (r->handle) { CloseNative(r->handle); r->handle = nullptr; }
            }
            if (r->worker.joinable()) r->worker.detach();
        }
    }
};
RequestTable g_requests;
int g_nextId = 1;

#ifdef _WIN32
HINTERNET Session() {
    static HINTERNET s = [] {
        HINTERNET h = WinHttpOpen(L"PrismEngine/1.0", WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_NO_PROXY_NAME, WINHTTP_NO_PROXY_BYPASS, 0);
        if (!h) h = WinHttpOpen(L"PrismEngine/1.0", WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_NO_PROXY_NAME, WINHTTP_NO_PROXY_BYPASS, 0);
        return h;
    }();
    return s;
}

std::string ErrorText(DWORD e) {
    switch (e) {
        case ERROR_WINHTTP_NAME_NOT_RESOLVED: return "Cannot resolve destination host";
        case ERROR_WINHTTP_CANNOT_CONNECT: return "Cannot connect to destination host";
        case ERROR_WINHTTP_TIMEOUT: return "Request timeout";
        case ERROR_WINHTTP_CONNECTION_ERROR: return "Connection error";
        case ERROR_WINHTTP_SECURE_FAILURE: return "SSL CA certificate error";
        case ERROR_WINHTTP_UNRECOGNIZED_SCHEME:
        case ERROR_WINHTTP_INVALID_URL: return "Malformed URL";
        case ERROR_WINHTTP_OPERATION_CANCELLED: return "Request aborted";
        case ERROR_WINHTTP_REDIRECT_FAILED: return "Redirect limit exceeded";
        default: return "Network error " + std::to_string(e);
    }
}

#endif  // _WIN32

std::string Trim(std::string s) {
    while (!s.empty() && (s.back() == '\r' || s.back() == '\n' || s.back() == ' ')) s.pop_back();
    size_t i = 0;
    while (i < s.size() && s[i] == ' ') ++i;
    return s.substr(i);
}

void RunFile(Request& r) {
    HttpResponse& res = *r.response;
    // file:///C:/path or file://C:/path
    std::string p = r.spec.url.substr(7);
    if (p.size() > 2 && p[0] == '/' && p[2] == ':') p.erase(0, 1);
    std::string decoded;
    for (size_t i = 0; i < p.size(); ++i) {
        if (p[i] == '%' && i + 2 < p.size()) { decoded += (char)std::strtol(p.substr(i + 1, 2).c_str(), nullptr, 16); i += 2; }
        else decoded += p[i];
    }
    if (r.spec.method != "GET" && r.spec.method != "HEAD") { res.kind = HttpResultKind::ConnectionError; res.error = "Only GET is supported for file:// URLs"; return; }
    if (!ReadBinaryFile(fs::path(Widen(decoded)), res.body)) { res.kind = HttpResultKind::ConnectionError; res.error = "Cannot read file " + decoded; return; }
    if (r.spec.method == "HEAD") res.body.clear();
    res.kind = HttpResultKind::Success;
    r.received = res.body.size();
    r.down = 1.0f;
}

#ifdef _WIN32
void RunHttp(Request& r) {
    HttpResponse& res = *r.response;
    auto fail = [&](HttpResultKind k, std::string msg) { res.kind = k; res.error = std::move(msg); };
    std::wstring url = Widen(r.spec.url);
    URL_COMPONENTS uc{sizeof(uc)};
    wchar_t host[512], path[4096], extra[4096];
    uc.lpszHostName = host; uc.dwHostNameLength = 512;
    uc.lpszUrlPath = path; uc.dwUrlPathLength = 4096;
    uc.lpszExtraInfo = extra; uc.dwExtraInfoLength = 4096;
    if (!WinHttpCrackUrl(url.c_str(), 0, 0, &uc)) return fail(HttpResultKind::ConnectionError, "Malformed URL");
    HINTERNET session = Session();
    if (!session) return fail(HttpResultKind::ConnectionError, "WinHTTP is unavailable");
    HINTERNET connect = WinHttpConnect(session, host, uc.nPort, 0);
    if (!connect) return fail(HttpResultKind::ConnectionError, ErrorText(GetLastError()));
    std::wstring target = std::wstring(path) + extra;
    if (target.empty()) target = L"/";
    HINTERNET req = WinHttpOpenRequest(connect, Widen(r.spec.method).c_str(), target.c_str(), nullptr, WINHTTP_NO_REFERER, WINHTTP_DEFAULT_ACCEPT_TYPES,
                                       uc.nScheme == INTERNET_SCHEME_HTTPS ? WINHTTP_FLAG_SECURE : 0);
    if (!req) { WinHttpCloseHandle(connect); return fail(HttpResultKind::ConnectionError, ErrorText(GetLastError())); }
    {
        std::lock_guard lock(r.handleMutex);
        if (r.aborted) { WinHttpCloseHandle(req); WinHttpCloseHandle(connect); return fail(HttpResultKind::ConnectionError, "Request aborted"); }
        r.handle = req;
    }
    auto closeAll = [&] {
        std::lock_guard lock(r.handleMutex);
        if (r.handle) { WinHttpCloseHandle(r.handle); r.handle = nullptr; }
        WinHttpCloseHandle(connect);
    };
    if (r.spec.timeoutSeconds > 0) {
        int ms = r.spec.timeoutSeconds * 1000;
        WinHttpSetTimeouts(req, ms, ms, ms, ms);
    }
    if (!r.spec.followRedirects) {
        DWORD policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
        WinHttpSetOption(req, WINHTTP_OPTION_REDIRECT_POLICY, &policy, sizeof(policy));
    }
    std::wstring headers;
    for (auto& [k, v] : r.spec.headers) headers += Widen(k) + L": " + Widen(v) + L"\r\n";
    BOOL ok = WinHttpSendRequest(req, headers.empty() ? WINHTTP_NO_ADDITIONAL_HEADERS : headers.c_str(), headers.empty() ? 0 : (DWORD)-1L,
                                 r.spec.body.empty() ? WINHTTP_NO_REQUEST_DATA : (LPVOID)r.spec.body.data(), (DWORD)r.spec.body.size(),
                                 (DWORD)r.spec.body.size(), 0);
    if (ok) r.up = 1.0f;
    if (ok) ok = WinHttpReceiveResponse(req, nullptr);
    if (!ok) {
        DWORD e = GetLastError();
        closeAll();
        return fail(HttpResultKind::ConnectionError, r.aborted ? "Request aborted" : ErrorText(e));
    }
    DWORD status = 0, size = sizeof(status);
    WinHttpQueryHeaders(req, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_HEADER_NAME_BY_INDEX, &status, &size, WINHTTP_NO_HEADER_INDEX);
    res.status = (long)status;
    // Response headers ("Name: value" lines after the status line).
    DWORD hlen = 0;
    WinHttpQueryHeaders(req, WINHTTP_QUERY_RAW_HEADERS_CRLF, WINHTTP_HEADER_NAME_BY_INDEX, nullptr, &hlen, WINHTTP_NO_HEADER_INDEX);
    std::string statusText;
    if (hlen > 0) {
        std::wstring raw(hlen / sizeof(wchar_t), L'\0');
        if (WinHttpQueryHeaders(req, WINHTTP_QUERY_RAW_HEADERS_CRLF, WINHTTP_HEADER_NAME_BY_INDEX, raw.data(), &hlen, WINHTTP_NO_HEADER_INDEX)) {
            std::string all = Narrow(raw.c_str());
            size_t s = 0;
            bool first = true;
            while (s < all.size()) {
                size_t e = all.find("\r\n", s);
                if (e == std::string::npos) e = all.size();
                std::string line = all.substr(s, e - s);
                s = e + 2;
                if (first) { statusText = line; first = false; continue; }
                size_t colon = line.find(':');
                if (colon != std::string::npos) res.headers.emplace_back(Trim(line.substr(0, colon)), Trim(line.substr(colon + 1)));
            }
        }
    }
    uint64_t total = 0;
    for (auto& [k, v] : res.headers)
        if (StrICmp(k.c_str(), "Content-Length") == 0) total = std::strtoull(v.c_str(), nullptr, 10);
    // Body.
    while (true) {
        DWORD avail = 0;
        if (!WinHttpQueryDataAvailable(req, &avail)) {
            DWORD e = GetLastError();
            closeAll();
            return fail(HttpResultKind::ConnectionError, r.aborted ? "Request aborted" : ErrorText(e));
        }
        if (avail == 0) break;
        size_t at = res.body.size();
        res.body.resize(at + avail);
        DWORD read = 0;
        if (!WinHttpReadData(req, res.body.data() + at, avail, &read)) {
            DWORD e = GetLastError();
            closeAll();
            return fail(HttpResultKind::ConnectionError, r.aborted ? "Request aborted" : ErrorText(e));
        }
        res.body.resize(at + read);
        r.received = res.body.size();
        if (total > 0) r.down = std::min(1.0f, (float)res.body.size() / (float)total);
    }
    closeAll();
    r.down = 1.0f;
    if (status >= 400) {
        res.kind = HttpResultKind::ProtocolError;
        res.error = statusText.empty() ? "HTTP/1.1 " + std::to_string(status) : statusText;
    } else {
        res.kind = HttpResultKind::Success;
    }
}

#else  // libcurl

// libcurl is loaded at run time (the system's copy: TLS, certificates and proxy settings come with it), so the
// engine has no build-time dependency on it. The constants are curl's stable ABI values.
struct Curl {
    void* (*easyInit)() = nullptr;
    void (*easyCleanup)(void*) = nullptr;
    int (*easySetopt)(void*, int, ...) = nullptr;
    int (*easyPerform)(void*) = nullptr;
    int (*easyGetinfo)(void*, int, ...) = nullptr;
    void* (*slistAppend)(void*, const char*) = nullptr;
    void (*slistFreeAll)(void*) = nullptr;
    const char* (*easyStrerror)(int) = nullptr;
    bool ok = false;
};

enum : int {
    kOptWriteData = 10001, kOptUrl = 10002, kOptTimeout = 13, kOptPostFields = 10015, kOptUserAgent = 10018,
    kOptHttpHeader = 10023, kOptCustomRequest = 10036, kOptNoProgress = 43, kOptNoBody = 44, kOptFollowLocation = 52,
    kOptPostFieldSize = 60, kOptConnectTimeout = 78, kOptNoSignal = 99, kOptAcceptEncoding = 10102,
    kOptWriteFunction = 20011, kOptHeaderData = 10029, kOptHeaderFunction = 20079, kOptXferInfoFunction = 20219,
    kOptXferInfoData = 10057, kInfoResponseCode = 0x200002,
};

const Curl& GetCurl() {
    static const Curl c = [] {
        Curl k;
        void* lib = nullptr;
        for (const char* name : {"libcurl.so.4", "libcurl.so", "libcurl-gnutls.so.4"}) {
            lib = os::LoadSharedLibrary(name);
            if (lib) break;
        }
        if (!lib) return k;
        k.easyInit = (void* (*)())os::Symbol(lib, "curl_easy_init");
        k.easyCleanup = (void (*)(void*))os::Symbol(lib, "curl_easy_cleanup");
        k.easySetopt = (int (*)(void*, int, ...))os::Symbol(lib, "curl_easy_setopt");
        k.easyPerform = (int (*)(void*))os::Symbol(lib, "curl_easy_perform");
        k.easyGetinfo = (int (*)(void*, int, ...))os::Symbol(lib, "curl_easy_getinfo");
        k.slistAppend = (void* (*)(void*, const char*))os::Symbol(lib, "curl_slist_append");
        k.slistFreeAll = (void (*)(void*))os::Symbol(lib, "curl_slist_free_all");
        k.easyStrerror = (const char* (*)(int))os::Symbol(lib, "curl_easy_strerror");
        k.ok = k.easyInit && k.easyCleanup && k.easySetopt && k.easyPerform && k.easyGetinfo && k.slistAppend && k.slistFreeAll;
        return k;
    }();
    return c;
}

struct TransferCtx {
    Request* req;
    std::string statusText;
};

size_t OnBody(char* p, size_t size, size_t n, void* ud) {
    auto* c = (TransferCtx*)ud;
    auto& body = c->req->response->body;
    body.insert(body.end(), (uint8_t*)p, (uint8_t*)p + size * n);
    c->req->received = body.size();
    return size * n;
}

size_t OnHeader(char* p, size_t size, size_t n, void* ud) {
    auto* c = (TransferCtx*)ud;
    std::string line = Trim(std::string(p, size * n));
    if (line.rfind("HTTP/", 0) == 0) {
        // A new status line (redirects produce several): start the header list over.
        c->statusText = line;
        c->req->response->headers.clear();
    } else {
        size_t colon = line.find(':');
        if (colon != std::string::npos) c->req->response->headers.emplace_back(Trim(line.substr(0, colon)), Trim(line.substr(colon + 1)));
    }
    return size * n;
}

int OnProgress(void* ud, int64_t dlTotal, int64_t dlNow, int64_t ulTotal, int64_t ulNow) {
    auto* c = (TransferCtx*)ud;
    if (c->req->aborted) return 1;   // aborts the transfer (CURLE_ABORTED_BY_CALLBACK)
    if (dlTotal > 0) c->req->down = std::min(1.0f, (float)dlNow / (float)dlTotal);
    if (ulTotal > 0) c->req->up = std::min(1.0f, (float)ulNow / (float)ulTotal);
    return 0;
}

std::string CurlErrorText(const Curl& k, int code) {
    switch (code) {
        case 1: case 3: return "Malformed URL";
        case 6: return "Cannot resolve destination host";
        case 7: return "Cannot connect to destination host";
        case 28: return "Request timeout";
        case 35: case 51: case 58: case 60: case 77: return "SSL CA certificate error";
        case 42: return "Request aborted";
        case 47: return "Redirect limit exceeded";
        default: return k.easyStrerror ? std::string(k.easyStrerror(code)) : "Network error " + std::to_string(code);
    }
}

void RunHttp(Request& r) {
    HttpResponse& res = *r.response;
    auto fail = [&](HttpResultKind k, std::string msg) { res.kind = k; res.error = std::move(msg); };
    const Curl& k = GetCurl();
    if (!k.ok) return fail(HttpResultKind::ConnectionError, "libcurl is not installed (install libcurl4 / curl-libs)");
    void* h = k.easyInit();
    if (!h) return fail(HttpResultKind::ConnectionError, "Cannot initialise libcurl");
    if (r.aborted) { k.easyCleanup(h); return fail(HttpResultKind::ConnectionError, "Request aborted"); }

    TransferCtx ctx{&r, {}};
    void* headers = nullptr;
    for (auto& [name, value] : r.spec.headers) headers = k.slistAppend(headers, (name + ": " + value).c_str());
    const std::string& method = r.spec.method;

    k.easySetopt(h, kOptUrl, r.spec.url.c_str());
    k.easySetopt(h, kOptUserAgent, "PrismEngine/1.0");
    k.easySetopt(h, kOptNoSignal, 1L);
    k.easySetopt(h, kOptAcceptEncoding, "");   // every encoding libcurl supports, decoded transparently
    k.easySetopt(h, kOptFollowLocation, r.spec.followRedirects ? 1L : 0L);
    if (r.spec.timeoutSeconds > 0) {
        k.easySetopt(h, kOptTimeout, (long)r.spec.timeoutSeconds);
        k.easySetopt(h, kOptConnectTimeout, (long)r.spec.timeoutSeconds);
    }
    if (method == "HEAD") k.easySetopt(h, kOptNoBody, 1L);
    else if (method != "GET") k.easySetopt(h, kOptCustomRequest, method.c_str());
    if (!r.spec.body.empty()) {
        k.easySetopt(h, kOptPostFields, (const char*)r.spec.body.data());
        k.easySetopt(h, kOptPostFieldSize, (long)r.spec.body.size());
    }
    if (headers) k.easySetopt(h, kOptHttpHeader, headers);
    k.easySetopt(h, kOptWriteFunction, &OnBody);
    k.easySetopt(h, kOptWriteData, &ctx);
    k.easySetopt(h, kOptHeaderFunction, &OnHeader);
    k.easySetopt(h, kOptHeaderData, &ctx);
    k.easySetopt(h, kOptNoProgress, 0L);
    k.easySetopt(h, kOptXferInfoFunction, &OnProgress);
    k.easySetopt(h, kOptXferInfoData, &ctx);

    int rc = k.easyPerform(h);
    long status = 0;
    if (rc == 0) k.easyGetinfo(h, kInfoResponseCode, &status);
    k.easyCleanup(h);
    if (headers) k.slistFreeAll(headers);

    if (rc != 0) {
        res.body.clear();
        return fail(HttpResultKind::ConnectionError, r.aborted ? "Request aborted" : CurlErrorText(k, rc));
    }
    res.status = status;
    r.down = 1.0f;
    if (status >= 400) {
        res.kind = HttpResultKind::ProtocolError;
        res.error = ctx.statusText.empty() ? "HTTP/1.1 " + std::to_string(status) : ctx.statusText;
    } else {
        res.kind = HttpResultKind::Success;
    }
}
#endif  // _WIN32

void Run(std::shared_ptr<Request> r) {
    const std::string& u = r->spec.url;
    if (u.rfind("file://", 0) == 0) RunFile(*r);
    else if (u.rfind("http://", 0) == 0 || u.rfind("https://", 0) == 0) RunHttp(*r);
    else { r->response->kind = HttpResultKind::ConnectionError; r->response->error = "Unsupported protocol in " + u; }
    r->done = true;
}

}  // namespace

int HttpClient::Begin(HttpRequestSpec spec) {
    auto r = std::make_shared<Request>();
    r->spec = std::move(spec);
    for (auto& c : r->spec.method) c = (char)std::toupper((unsigned char)c);
    int id;
    {
        std::lock_guard lock(g_mutex);
        id = g_nextId++;
        g_requests[id] = r;
    }
    r->worker = std::thread(Run, r);
    return id;
}

int HttpClient::Poll(int id, float* down, float* up, uint64_t* bytes) {
    std::shared_ptr<Request> r;
    {
        std::lock_guard lock(g_mutex);
        auto it = g_requests.find(id);
        if (it == g_requests.end()) return -1;
        r = it->second;
    }
    if (down) *down = r->down;
    if (up) *up = r->up;
    if (bytes) *bytes = r->received;
    return r->done ? 1 : 0;
}

std::shared_ptr<const HttpResponse> HttpClient::Result(int id) {
    std::lock_guard lock(g_mutex);
    auto it = g_requests.find(id);
    if (it == g_requests.end() || !it->second->done) return nullptr;
    return it->second->response;
}

void HttpClient::Abort(int id) {
    std::shared_ptr<Request> r;
    {
        std::lock_guard lock(g_mutex);
        auto it = g_requests.find(id);
        if (it == g_requests.end()) return;
        r = it->second;
    }
    std::lock_guard lock(r->handleMutex);
    r->aborted = true;
    if (r->handle) { CloseNative(r->handle); r->handle = nullptr; }   // unblocks the worker
}

void HttpClient::Release(int id) {
    Abort(id);
    std::shared_ptr<Request> r;
    {
        std::lock_guard lock(g_mutex);
        auto it = g_requests.find(id);
        if (it == g_requests.end()) return;
        r = it->second;
        g_requests.erase(it);
    }
    if (r->worker.joinable()) r->worker.join();
}

HttpResponse HttpClient::Fetch(HttpRequestSpec spec) {
    int id = Begin(std::move(spec));
    while (Poll(id) == 0) std::this_thread::sleep_for(std::chrono::milliseconds(1));
    HttpResponse res = *Result(id);
    Release(id);
    return res;
}

int HttpClient::ActiveCount() {
    std::lock_guard lock(g_mutex);
    int n = 0;
    for (auto& [id, r] : g_requests) if (!r->done) ++n;
    return n;
}

bool DecodeImage(const uint8_t* data, size_t size, int& w, int& h, std::vector<uint8_t>& rgba) {
    int c = 0;
    stbi_uc* px = stbi_load_from_memory(data, (int)size, &w, &h, &c, 4);
    if (!px) return false;
    rgba.assign(px, px + (size_t)w * h * 4);
    stbi_image_free(px);
    return true;
}

}  // namespace prism
