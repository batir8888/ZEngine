using System;
using System.Collections.Generic;
using System.Runtime.CompilerServices;
using System.Text;
using System.Text.Json;
using ZEngine.Interop;

namespace ZEngine
{
    // Something that finishes later: yield it from a coroutine or await it.
    public class AsyncOperation : YieldInstruction
    {
        public virtual bool isDone => true;
        public virtual float progress => isDone ? 1f : 0f;
        public int priority { get; set; }
        public bool allowSceneActivation { get; set; } = true;

        Action<AsyncOperation>? _completed;
        bool _fired;
        // Called on the main thread once the operation is done (immediately if it already is).
        public event Action<AsyncOperation> completed
        {
            add { if (_fired) value(this); else _completed += value; }
            remove { _completed -= value; }
        }
        internal void FireCompleted()
        {
            if (_fired) return;
            _fired = true;
            _completed?.Invoke(this);
            _completed = null;
        }

        public Awaiter GetAwaiter() => new Awaiter(this);

        public readonly struct Awaiter : INotifyCompletion
        {
            readonly AsyncOperation _op;
            internal Awaiter(AsyncOperation op) { _op = op; }
            public bool IsCompleted => _op.isDone;
            public void OnCompleted(Action continuation) => _op.completed += _ => continuation();
            public void GetResult() { }
        }
    }
}

namespace ZEngine.Networking
{
    public enum WebRequestResult { InProgress, Success, ConnectionError, ProtocolError, DataProcessingError }

    // ---------------------------------------------------------------- handlers
    public class DownloadHandler : IDisposable
    {
        internal byte[]? _data;
        public byte[] data => _data ?? Array.Empty<byte>();
        public string text => _data == null ? "" : Encoding.UTF8.GetString(_data);
        public bool isDone { get; internal set; }
        public string error { get; internal set; } = "";
        // Turns the received bytes into the handler's content; false = DataProcessingError.
        internal virtual bool Receive(byte[] bytes) { _data = bytes; return true; }
        public void Dispose() { }
    }

    public sealed class DownloadHandlerBuffer : DownloadHandler
    {
        public static string GetContent(WebRequest www) => www.downloadHandler?.text ?? "";
    }

    public sealed class DownloadHandlerTexture : DownloadHandler
    {
        public Texture2D? texture { get; private set; }
        internal override bool Receive(byte[] bytes)
        {
            _data = bytes;
            var t = new Texture2D(1, 1);
            if (!t.LoadImage(bytes)) { error = "Failed to decode the image"; return false; }
            texture = t;
            return true;
        }
        public static Texture2D? GetContent(WebRequest www) => (www.downloadHandler as DownloadHandlerTexture)?.texture;
    }

    public sealed class DownloadHandlerFile : DownloadHandler
    {
        readonly string _path;
        public DownloadHandlerFile(string path) { _path = path; }
        internal override bool Receive(byte[] bytes)
        {
            try { System.IO.File.WriteAllBytes(_path, bytes); return true; }
            catch (Exception e) { error = e.Message; return false; }
        }
    }

    public class UploadHandler : IDisposable
    {
        public byte[] data { get; protected set; } = Array.Empty<byte>();
        public string? contentType { get; set; }
        public void Dispose() { }
    }

    public sealed class UploadHandlerRaw : UploadHandler
    {
        public UploadHandlerRaw(byte[]? data) { this.data = data ?? Array.Empty<byte>(); }
    }

    // Form fields for POST: urlencoded, or multipart when binary data is added.
    public sealed class WWWForm
    {
        readonly List<(string name, byte[] data, string? fileName, string? mime)> _fields = new();
        bool _multipart;
        readonly string _boundary = "----ZEngineFormBoundary" + Guid.NewGuid().ToString("N");

        public void AddField(string fieldName, string value) => _fields.Add((fieldName, Encoding.UTF8.GetBytes(value ?? ""), null, null));
        public void AddField(string fieldName, int i) => AddField(fieldName, i.ToString(System.Globalization.CultureInfo.InvariantCulture));
        public void AddBinaryData(string fieldName, byte[] contents, string? fileName = null, string? mimeType = null)
        {
            _fields.Add((fieldName, contents ?? Array.Empty<byte>(), fileName ?? "file.dat", mimeType ?? "application/octet-stream"));
            _multipart = true;
        }

        public Dictionary<string, string> headers => new() { ["Content-Type"] = ContentType };
        internal string ContentType => _multipart ? "multipart/form-data; boundary=" + _boundary : "application/x-www-form-urlencoded";

        public byte[] data
        {
            get
            {
                if (!_multipart)
                {
                    var sb = new StringBuilder();
                    foreach (var f in _fields)
                    {
                        if (sb.Length > 0) sb.Append('&');
                        sb.Append(Uri.EscapeDataString(f.name)).Append('=').Append(Uri.EscapeDataString(Encoding.UTF8.GetString(f.data)));
                    }
                    return Encoding.UTF8.GetBytes(sb.ToString());
                }
                var ms = new System.IO.MemoryStream();
                void W(string s) { byte[] b = Encoding.UTF8.GetBytes(s); ms.Write(b, 0, b.Length); }
                foreach (var f in _fields)
                {
                    W("--" + _boundary + "\r\n");
                    if (f.fileName == null) W($"Content-Disposition: form-data; name=\"{f.name}\"\r\n\r\n");
                    else W($"Content-Disposition: form-data; name=\"{f.name}\"; filename=\"{f.fileName}\"\r\nContent-Type: {f.mime}\r\n\r\n");
                    ms.Write(f.data, 0, f.data.Length);
                    W("\r\n");
                }
                W("--" + _boundary + "--\r\n");
                return ms.ToArray();
            }
        }
    }

    // ---------------------------------------------------------------- request
    // HTTP(S) and file:// requests (FR-NET-05). Create with Get/Post/Put/Delete/Head, then SendWebRequest() and
    // yield or await the returned operation; read result, responseCode, error and downloadHandler afterwards.
    public sealed unsafe class WebRequest : IDisposable
    {
        public const string kHttpVerbGET = "GET", kHttpVerbPOST = "POST", kHttpVerbPUT = "PUT", kHttpVerbDELETE = "DELETE", kHttpVerbHEAD = "HEAD";

        public string url { get; set; }
        public string method { get; set; }
        public int timeout { get; set; }               // seconds, 0 = none
        public int redirectLimit { get; set; } = 32;   // 0 = do not follow redirects
        public DownloadHandler? downloadHandler { get; set; }
        public UploadHandler? uploadHandler { get; set; }
        public bool disposeDownloadHandlerOnDispose { get; set; } = true;

        public WebRequestResult result { get; private set; } = WebRequestResult.InProgress;
        public long responseCode { get; private set; }
        public string? error { get; private set; }
        public bool isDone { get; private set; }
        public float downloadProgress { get; private set; }
        public float uploadProgress { get; private set; }
        public ulong downloadedBytes { get; private set; }

        readonly List<(string, string)> _requestHeaders = new();
        Dictionary<string, string>? _responseHeaders;
        int _id;
        WebRequestAsyncOperation? _op;

        public WebRequest(string url, string method = kHttpVerbGET, DownloadHandler? downloadHandler = null, UploadHandler? uploadHandler = null)
        {
            this.url = url;
            this.method = method;
            this.downloadHandler = downloadHandler;
            this.uploadHandler = uploadHandler;
        }

        public static WebRequest Get(string uri) => new(uri, kHttpVerbGET, new DownloadHandlerBuffer());
        public static WebRequest Delete(string uri) => new(uri, kHttpVerbDELETE);
        public static WebRequest Head(string uri) => new(uri, kHttpVerbHEAD);
        public static WebRequest Put(string uri, byte[] data) => new(uri, kHttpVerbPUT, new DownloadHandlerBuffer(), new UploadHandlerRaw(data) { contentType = "application/octet-stream" });
        public static WebRequest Put(string uri, string data) => new(uri, kHttpVerbPUT, new DownloadHandlerBuffer(), new UploadHandlerRaw(Encoding.UTF8.GetBytes(data)) { contentType = "text/plain" });
        public static WebRequest Post(string uri, string postData, string contentType)
            => new(uri, kHttpVerbPOST, new DownloadHandlerBuffer(), new UploadHandlerRaw(Encoding.UTF8.GetBytes(postData ?? "")) { contentType = contentType });
        public static WebRequest Post(string uri, WWWForm form)
            => new(uri, kHttpVerbPOST, new DownloadHandlerBuffer(), new UploadHandlerRaw(form.data) { contentType = form.ContentType });
        public static WebRequest PostWwwForm(string uri, string form) => Post(uri, form, "application/x-www-form-urlencoded");

        public void SetRequestHeader(string name, string value)
        {
            if (string.IsNullOrEmpty(name)) throw new ArgumentException("Header name cannot be empty");
            _requestHeaders.RemoveAll(h => string.Equals(h.Item1, name, StringComparison.OrdinalIgnoreCase));
            _requestHeaders.Add((name, value ?? ""));
        }
        public string? GetRequestHeader(string name)
        {
            foreach (var (k, v) in _requestHeaders) if (string.Equals(k, name, StringComparison.OrdinalIgnoreCase)) return v;
            return null;
        }
        public string? GetResponseHeader(string name)
        {
            if (_responseHeaders == null) return null;
            foreach (var kv in _responseHeaders) if (string.Equals(kv.Key, name, StringComparison.OrdinalIgnoreCase)) return kv.Value;
            return null;
        }
        public Dictionary<string, string>? GetResponseHeaders() => _responseHeaders;

        public WebRequestAsyncOperation SendWebRequest()
        {
            if (_op != null) throw new InvalidOperationException("WebRequest has already been sent");
            _op = new WebRequestAsyncOperation(this);
            if (Native.Api.HttpBegin == null) { Finish(WebRequestResult.ConnectionError, 0, "Networking is unavailable"); return _op; }
            using var ms = new System.IO.MemoryStream();
            using (var w = new Utf8JsonWriter(ms))
            {
                w.WriteStartObject();
                w.WriteString("method", method);
                w.WriteString("url", url);
                w.WriteNumber("timeout", timeout);
                w.WriteBoolean("redirects", redirectLimit > 0);
                w.WriteStartArray("headers");
                bool hasType = false;
                foreach (var (k, v) in _requestHeaders)
                {
                    hasType |= string.Equals(k, "Content-Type", StringComparison.OrdinalIgnoreCase);
                    w.WriteStartArray(); w.WriteStringValue(k); w.WriteStringValue(v); w.WriteEndArray();
                }
                if (!hasType && uploadHandler?.contentType is { Length: > 0 } ct) { w.WriteStartArray(); w.WriteStringValue("Content-Type"); w.WriteStringValue(ct); w.WriteEndArray(); }
                w.WriteEndArray();
                w.WriteEndObject();
            }
            ms.WriteByte(0);
            byte[] spec = ms.ToArray(), body = uploadHandler?.data ?? Array.Empty<byte>();
            fixed (byte* s = spec) fixed (byte* b = body) _id = Native.Api.HttpBegin(s, body.Length > 0 ? b : null, body.Length);
            if (_id <= 0) Finish(WebRequestResult.ConnectionError, 0, "Malformed request");
            else WebRequestPump.Track(this);
            return _op;
        }

        // Polled once per frame by WebRequestPump (and whenever isDone is asked through the operation).
        internal bool Update()
        {
            if (isDone) return true;
            if (_id <= 0) return true;
            float* p = stackalloc float[3];
            int state = Native.Api.HttpPoll(_id, p);
            downloadProgress = p[0] < 0 ? 0f : p[0];
            uploadProgress = p[1];
            downloadedBytes = (ulong)p[2];
            if (state == 0) return false;
            if (state < 0) { Finish(WebRequestResult.ConnectionError, 0, "Request was released"); return true; }
            byte[] info = new byte[65536];
            int n;
            fixed (byte* i = info) n = Native.Api.HttpResult(_id, i, info.Length, null, 0);
            byte[] data = n > 0 ? new byte[n] : Array.Empty<byte>();
            if (n > 0) fixed (byte* i = info) fixed (byte* d = data) Native.Api.HttpResult(_id, i, info.Length, d, n);
            Native.Api.HttpRelease(_id);
            _id = 0;
            int len = Array.IndexOf(info, (byte)0);
            using JsonDocument doc = JsonDocument.Parse(Encoding.UTF8.GetString(info, 0, len < 0 ? info.Length : len));
            JsonElement root = doc.RootElement;
            _responseHeaders = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (JsonElement h in root.GetProperty("headers").EnumerateArray()) _responseHeaders[h[0].GetString()!] = h[1].GetString()!;
            var kind = (WebRequestResult)root.GetProperty("kind").GetInt32();
            string err = root.GetProperty("error").GetString() ?? "";
            long status = root.GetProperty("status").GetInt64();
            downloadedBytes = (ulong)data.Length;
            if (downloadHandler != null && kind != WebRequestResult.ConnectionError)
            {
                if (!downloadHandler.Receive(data) && kind == WebRequestResult.Success) { kind = WebRequestResult.DataProcessingError; err = downloadHandler.error; }
                downloadHandler.isDone = true;
            }
            downloadProgress = 1f;
            Finish(kind, status, kind == WebRequestResult.Success ? null : err);
            return true;
        }

        void Finish(WebRequestResult r, long status, string? err)
        {
            result = r;
            responseCode = status;
            error = err;
            isDone = true;
        }

        internal WebRequestAsyncOperation? Operation => _op;

        public void Abort()
        {
            if (isDone) return;
            if (_id > 0) { Native.Api.HttpRelease(_id); _id = 0; }
            Finish(WebRequestResult.ConnectionError, 0, "Request aborted");
        }

        public void Dispose()
        {
            if (_id > 0) { Native.Api.HttpRelease(_id); _id = 0; }
            if (disposeDownloadHandlerOnDispose) downloadHandler?.Dispose();
            uploadHandler?.Dispose();
            GC.SuppressFinalize(this);
        }

        ~WebRequest()
        {
            if (_id > 0 && Native.Api.HttpRelease != null) Native.Api.HttpRelease(_id);
        }

        public static string EscapeURL(string s) => Uri.EscapeDataString(s ?? "");
        public static string UnEscapeURL(string s) => Uri.UnescapeDataString(s ?? "");
    }

    public sealed class WebRequestAsyncOperation : AsyncOperation
    {
        public WebRequest webRequest { get; }
        internal WebRequestAsyncOperation(WebRequest r) { webRequest = r; }
        public override bool isDone => webRequest.isDone || webRequest.Update();
        public override float progress => webRequest.isDone ? 1f : webRequest.downloadProgress * 0.9f;
    }

    // Texture downloads: WebRequestTexture.GetTexture(url) + DownloadHandlerTexture.GetContent(request).
    public static class WebRequestTexture
    {
        public static WebRequest GetTexture(string uri) => new(uri, WebRequest.kHttpVerbGET, new DownloadHandlerTexture());
    }

    // Finishes requests and raises `completed` on the main thread once per frame.
    internal static class WebRequestPump
    {
        static readonly List<WebRequest> s_active = new();
        static int s_activeCount;
        static int s_frame = -1;

        internal static void Track(WebRequest r)
        {
            lock (s_active)
            {
                s_active.Add(r);
                System.Threading.Volatile.Write(ref s_activeCount, s_active.Count);
            }
        }

        internal static void Pump()
        {
            if (System.Threading.Volatile.Read(ref s_activeCount) == 0) return;
            int frame = Time.frameCount;
            if (frame == s_frame) return;
            s_frame = frame;
            Poll();
        }

        // Also used by blocking waits (tests, editor tools).
        internal static void Poll()
        {
            if (System.Threading.Volatile.Read(ref s_activeCount) == 0) return;
            WebRequest[] list;
            lock (s_active) { if (s_active.Count == 0) return; list = s_active.ToArray(); }
            foreach (WebRequest r in list)
            {
                if (!r.isDone && !r.Update()) continue;
                lock (s_active)
                {
                    s_active.Remove(r);
                    System.Threading.Volatile.Write(ref s_activeCount, s_active.Count);
                }
                try { r.Operation?.FireCompleted(); }
                catch (Exception e) { Debug.LogException(e); }
            }
        }
    }
}
