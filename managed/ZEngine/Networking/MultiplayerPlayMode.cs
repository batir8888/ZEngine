using System;
using System.Net;

namespace ZEngine.Networking;

/// <summary>Per-process launch settings supplied by the editor's Multiplayer Play Mode.</summary>
public static class MultiplayerPlayMode
{
    static string? Read(string name) => OperatingSystem.IsBrowser() ? null :
        Environment.GetEnvironmentVariable("ZENGINE_MULTIPLAYER_" + name);

    public static bool Active => Read("MODE") is "dedicated" or "peer";
    public static bool PeerHosted => Read("MODE") == "peer";
    /// <summary>Zero for the server or coordinator. Virtual players start at one.</summary>
    public static int PlayerIndex => int.TryParse(Read("PLAYER"), out int index) ? index : 0;
    public static int PlayerCount => int.TryParse(Read("COUNT"), out int count) ? count : 0;
    public static IPEndPoint Address => new(IPAddress.Loopback, int.Parse(Read("PORT")
        ?? throw new InvalidOperationException("No multiplayer group is running.")));
    public static byte[] Key => Convert.FromBase64String(Read("KEY")
        ?? throw new InvalidOperationException("No multiplayer group is running."));
}
