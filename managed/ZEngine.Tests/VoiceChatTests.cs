using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Net;
using System.Net.Http;
using System.Net.Sockets;
using System.Threading;
using System.Threading.Tasks;
using Xunit;
using ZEngine;
using ZEnginePackages.Voice;

namespace ZEngine.Tests
{
    public sealed class VoiceChatTests
    {
        sealed class VirtualMicBackend : IVoiceAudioBackend
        {
            readonly ConcurrentQueue<float> _micSamples = new();
            public int SampleRate { get; private set; }
            public bool Recording { get; private set; }

            public void FeedMicrophone(ReadOnlySpan<float> samples)
            {
                for (int i = 0; i < samples.Length; i++) _micSamples.Enqueue(samples[i]);
            }

            public string[] GetInputDevices() => new[] { "Virtual Mic" };
            public int StartMicrophone(string? deviceName, int sampleRate) { SampleRate = sampleRate; Recording = true; return sampleRate; }
            public void StopMicrophone() { Recording = false; }

            public int ReadMicrophone(Span<float> destination)
            {
                int n = 0;
                while (n < destination.Length && _micSamples.TryDequeue(out float s))
                    destination[n++] = s;
                return n;
            }

            public bool StartSpeakerStream(AudioSource source, int sampleRate) => true;
            public int PushSpeakerSamples(AudioSource source, ReadOnlySpan<float> samples) => samples.Length;
            public void StopSpeakerStream(AudioSource source) { }
            public void ConfigureSpeaker(AudioSource source, VoiceChannelKind kind, float maxDistance, string mixerGroup) { }
        }

        [Fact]
        public void ImaAdpcmCodec_RoundTripPreservesToneWithGoodSnr()
        {
            var codec = new ImaAdpcmCodec();
            const int n = 480; // 20 ms @ 24 kHz
            float[] input = new float[n];
            for (int i = 0; i < n; i++)
                input[i] = MathF.Sin(2f * MathF.PI * 440f * i / 24000f) * 0.65f;

            byte[] encoded = new byte[ImaAdpcmCodec.EncodedLength(n)];
            int encBytes = codec.Encode(input, encoded);
            Assert.Equal(244, encBytes);

            float[] decoded = new float[n];
            int decSamples = codec.Decode(encoded, n, decoded);
            Assert.Equal(n, decSamples);

            double sigSq = 0, errSq = 0;
            for (int i = 0; i < n; i++)
            {
                double d = input[i] - decoded[i];
                sigSq += input[i] * input[i];
                errSq += d * d;
            }
            double snrDb = 10.0 * Math.Log10(sigSq / Math.Max(errSq, 1e-12));
            Assert.True(snrDb > 24.0, $"Expected SNR > 24 dB, got {snrDb:F2} dB");
        }

        [Fact]
        public void Vad_TriggersOnSpeechAndHoldsThroughBriefPause()
        {
            var vad = new VoiceActivityDetector { ThresholdDb = -35f, HoldSeconds = 0.2f };
            float[] silence = new float[480];
            float[] speech = new float[480];
            for (int i = 0; i < speech.Length; i++)
                speech[i] = MathF.Sin(2f * MathF.PI * 300f * i / 24000f) * 0.25f;

            Assert.False(vad.ProcessFrame(silence, 0.02f));
            Assert.True(vad.ProcessFrame(speech, 0.02f));
            Assert.True(vad.Level > 0.3f);

            // Brief pause (40 ms < 200 ms hold) keeps VAD open.
            Assert.True(vad.ProcessFrame(silence, 0.02f));
            Assert.True(vad.ProcessFrame(silence, 0.02f));

            // After hold expires, VAD closes.
            for (int i = 0; i < 12; i++) vad.ProcessFrame(silence, 0.02f);
            Assert.False(vad.IsVoiceActive);
        }

        [Fact]
        public void JitterBuffer_ReordersOutOfOrderFramesAndConcealsSingleLoss()
        {
            var jb = new VoiceJitterBuffer(capacityFrames: 16, targetDelayFrames: 3, maxFrameSamples: 16);
            float[] f1 = new float[4] { 0.1f, 0.1f, 0.1f, 0.1f };
            float[] f2 = new float[4] { 0.2f, 0.2f, 0.2f, 0.2f };
            float[] f3 = new float[4] { 0.3f, 0.3f, 0.3f, 0.3f };
            float[] f5 = new float[4] { 0.5f, 0.5f, 0.5f, 0.5f };

            // Push out of order: 1, 3, 2, 5 (missing 4).
            jb.Push(1, f1);
            jb.Push(3, f3);
            jb.Push(2, f2);
            jb.Push(5, f5);

            float[] outBuf = new float[4];
            Assert.Equal(4, jb.Pop(outBuf));
            Assert.Equal(0.1f, outBuf[0], 3);
            Assert.Equal(4, jb.Pop(outBuf));
            Assert.Equal(0.2f, outBuf[0], 3);
            Assert.Equal(4, jb.Pop(outBuf));
            Assert.Equal(0.3f, outBuf[0], 3);

            // Frame 4 is missing -> concealed as decayed copy of frame 3 (0.3 * 0.6 = 0.18).
            Assert.Equal(4, jb.Pop(outBuf));
            Assert.InRange(outBuf[0], 0.17f, 0.19f);
            Assert.Equal(1, jb.ConcealedLost);

            // Frame 5 arrives cleanly next.
            Assert.Equal(4, jb.Pop(outBuf));
            Assert.Equal(0.5f, outBuf[0], 3);
        }

        [Fact]
        public void X25519_MatchesRfc7748Section6_1TestVector()
        {
            byte[] alicePriv = Convert.FromHexString("77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a");
            byte[] aliceExpectedPub = Convert.FromHexString("8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a");
            byte[] bobPriv = Convert.FromHexString("5dab087e624a8a4b79e17f8b83800ee66f3bb1292618b6fd1c2f8b27ff88e0eb");
            byte[] bobExpectedPub = Convert.FromHexString("de9edb7d7b7dc1b4d35b61c2ece435373f8343c85b78674dadfc7e146f882b4f");
            byte[] expectedShared = Convert.FromHexString("4a5d9d5ba4ce2de1728e3bf480350f25e07e21c947d19e3376f09b3c1e161742");

            byte[] alicePub = VoiceX25519.ComputePublicKey(alicePriv);
            byte[] bobPub = VoiceX25519.ComputePublicKey(bobPriv);
            Assert.Equal(aliceExpectedPub, alicePub);
            Assert.Equal(bobExpectedPub, bobPub);

            Assert.True(VoiceX25519.TryComputeSharedSecret(alicePriv, bobPub, out byte[] sharedA));
            Assert.True(VoiceX25519.TryComputeSharedSecret(bobPriv, alicePub, out byte[] sharedB));
            Assert.Equal(expectedShared, sharedA);
            Assert.Equal(expectedShared, sharedB);
        }

        [Fact]
        public void InputPreprocessor_RemovesDcOffsetAndLimitsPeaks()
        {
            var dsp = new VoiceInputPreprocessor();
            dsp.Configure(24000, 80f);
            float[] dc = new float[2400];
            Array.Fill(dc, 0.5f);
            dsp.ProcessInPlace(dc, gain: 1f, enableHighPass: true);
            // After settling (~100 ms), constant DC offset must decay close to 0.
            Assert.True(MathF.Abs(dc[^1]) < 0.02f, $"DC tail too high: {dc[^1]}");

            float[] loud = { 4.0f, -4.0f };
            dsp.ProcessInPlace(loud, gain: 1f, enableHighPass: false);
            Assert.InRange(loud[0], 0.95f, 1.0f);
            Assert.InRange(loud[1], -1.0f, -0.95f);
        }

        [Fact]
        public void VoiceToken_CreateAndVerifyEnforcesExpiryAndUser()
        {
            string tok = VoiceToken.Create("my-secret", "alice", "match:*", ttlSeconds: 100, nowUnixSeconds: 1000);
            Assert.True(VoiceToken.Verify("my-secret", tok, "alice", nowUnixSeconds: 1050));
            Assert.False(VoiceToken.Verify("my-secret", tok, "bob", nowUnixSeconds: 1050));
            Assert.False(VoiceToken.Verify("my-secret", tok, "alice", nowUnixSeconds: 1200));
            Assert.False(VoiceToken.Verify("bad-secret", tok, "alice", nowUnixSeconds: 1050));
        }

        static string? FindVoiceServiceBinary()
        {
            string dir = AppContext.BaseDirectory;
            for (int i = 0; i < 8; i++)
            {
                string candidate = Path.Combine(dir, "Temp", "zengine-voice.exe");
                if (File.Exists(candidate)) return candidate;
                string linuxCandidate = Path.Combine(dir, "Temp", "zengine-voice");
                if (File.Exists(linuxCandidate)) return linuxCandidate;
                string? parent = Directory.GetParent(dir)?.FullName;
                if (parent == null) break;
                dir = parent;
            }
            return null;
        }

        static int GetFreeTcpPort()
        {
            using var l = new TcpListener(IPAddress.Loopback, 0);
            l.Start();
            return ((IPEndPoint)l.LocalEndpoint).Port;
        }

        static int GetFreeUdpPort()
        {
            using var u = new UdpClient(new IPEndPoint(IPAddress.Loopback, 0));
            return ((IPEndPoint)u.Client.LocalEndPoint!).Port;
        }

        [Fact]
        public async Task EndToEnd_CSharpUdpAndWebSocketClientsTalkThroughBloodVoiceService()
        {
            string? exe = FindVoiceServiceBinary();
            if (exe == null) return; // Built on demand via `blood build` in services/zengine-voice.

            int udpPort = GetFreeUdpPort();
            int wsPort = GetFreeTcpPort();
            const string secret = "e2e-vivox-secret-key";

            var psi = new ProcessStartInfo(exe)
            {
                Arguments = $"--bind 127.0.0.1 --udp-port {udpPort} --ws-port {wsPort} --secret {secret} --require-tokens --require-udp-encryption",
                UseShellExecute = false,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                CreateNoWindow = true,
            };
            using var proc = Process.Start(psi)!;
            try
            {
                // Wait for Blood HTTP /health endpoint to come up.
                using var http = new HttpClient { Timeout = TimeSpan.FromSeconds(2) };
                bool healthy = false;
                for (int i = 0; i < 40; i++)
                {
                    try
                    {
                        string body = await http.GetStringAsync($"http://127.0.0.1:{wsPort}/health");
                        if (body.Contains("ok")) { healthy = true; break; }
                    }
                    catch { await Task.Delay(50); }
                }
                Assert.True(healthy, "Blood voice service /health did not respond in time");

                var micA = new VirtualMicBackend();
                var micB = new VirtualMicBackend();
                var micC = new VirtualMicBackend();

                using var alice = new VoiceClient(micA);
                using var bob = new VoiceClient(micB);
                using var carol = new VoiceClient(micC);

                // Alice (UDP), Bob (WebSocket — same path as Web player), Carol (UDP).
                // All authenticate with C#-minted Vivox HMAC-SHA256 tokens verified by Blood's std.crypto.
                alice.Connect(new VoiceConnectionConfig
                {
                    UdpEndPoint = new IPEndPoint(IPAddress.Loopback, udpPort),
                    Token = VoiceToken.Create(secret, "alice", "*"),
                    UserId = "alice",
                    DisplayName = "Alice",
                });
                bob.Connect(new VoiceConnectionConfig
                {
                    WebSocketUri = new Uri($"ws://127.0.0.1:{wsPort}/voice"),
                    PreferWebSocket = true,
                    Token = VoiceToken.Create(secret, "bob", "*"),
                    UserId = "bob",
                    DisplayName = "Bob",
                });
                carol.Connect(new VoiceConnectionConfig
                {
                    UdpEndPoint = new IPEndPoint(IPAddress.Loopback, udpPort),
                    Token = VoiceToken.Create(secret, "carol", "*"),
                    UserId = "carol",
                    DisplayName = "Carol",
                });

                alice.TransmissionMode = VoiceTransmissionMode.PushToTalk;
                alice.PushToTalkActive = true;

                // All join 3D proximity channel (maxDistance = 15 m) + Alice & Carol join Radio channel.
                alice.JoinChannel("world", VoiceChannelKind.Positional, 15f);
                bob.JoinChannel("world", VoiceChannelKind.Positional, 15f);
                carol.JoinChannel("world", VoiceChannelKind.Positional, 15f);
                alice.JoinChannel("squad-radio", VoiceChannelKind.Radio, 0f);
                carol.JoinChannel("squad-radio", VoiceChannelKind.Radio, 0f);

                int bobReceivedFrames = 0;
                int carolWorldFrames = 0;
                int carolRadioFrames = 0;
                float3 bobSawAlicePos = default;
                float[]? bobLastSamples = null;

                bob.DecodedAudioReceived += (uid, cid, samples, pos, hasPos) =>
                {
                    if (uid == "alice")
                    {
                        bobReceivedFrames++;
                        if (hasPos) bobSawAlicePos = pos;
                        bobLastSamples = samples.ToArray();
                    }
                };
                carol.DecodedAudioReceived += (uid, cid, samples, pos, hasPos) =>
                {
                    if (uid == "alice")
                    {
                        foreach (var ch in carol.Channels)
                        {
                            if (ch.ChannelId == cid && ch.Name == "world") carolWorldFrames++;
                            if (ch.ChannelId == cid && ch.Name == "squad-radio") carolRadioFrames++;
                        }
                    }
                };

                // Pump until all three are connected and joined.
                for (int i = 0; i < 80; i++)
                {
                    alice.Update(); bob.Update(); carol.Update();
                    if (alice.IsConnected && bob.IsConnected && carol.IsConnected &&
                        alice.Channels.Count == 2 && bob.Channels.Count == 1 && carol.Channels.Count == 2)
                        break;
                    await Task.Delay(15);
                }
                Assert.True(alice.IsConnected && bob.IsConnected && carol.IsConnected);
                Assert.True(alice.IsEncrypted, "UDP client Alice must negotiate X25519 + AES-256-GCM");
                Assert.True(carol.IsEncrypted, "UDP client Carol must negotiate X25519 + AES-256-GCM");
                Assert.False(bob.IsEncrypted, "WebSocket client relies on WSS/TLS transport encryption");

                // Place Alice at (1, 2, 3), Bob at (6, 2, 3) (5 m away -> in range), Carol at (50, 2, 3) (49 m -> culled).
                alice.UpdateListenerPosition(new float3(1f, 2f, 3f));
                bob.UpdateListenerPosition(new float3(6f, 2f, 3f));
                carol.UpdateListenerPosition(new float3(50f, 2f, 3f));
                for (int i = 0; i < 10; i++)
                {
                    alice.Update(); bob.Update(); carol.Update();
                    await Task.Delay(15);
                }

                // Alice speaks 4 frames (80 ms) of 440 Hz tone on 3D proximity channel "world".
                alice.ActiveTransmitChannel = "world";
                float[] tone = new float[480 * 4];
                for (int i = 0; i < tone.Length; i++)
                    tone[i] = MathF.Sin(2f * MathF.PI * 440f * i / 24000f) * 0.5f;
                micA.FeedMicrophone(tone);

                for (int i = 0; i < 40; i++)
                {
                    alice.Update(); bob.Update(); carol.Update();
                    if (bobReceivedFrames >= 4) break;
                    await Task.Delay(15);
                }

                Assert.True(bobReceivedFrames >= 4, $"WebSocket Bob expected >= 4 proximity frames, got {bobReceivedFrames}");
                Assert.Equal(0, carolWorldFrames); // Carol was culled by Blood server at 49 m > 15 m!
                Assert.InRange(bobSawAlicePos.x, 0.99f, 1.01f);
                Assert.InRange(bobSawAlicePos.y, 1.99f, 2.01f);
                Assert.InRange(bobSawAlicePos.z, 2.99f, 3.01f);
                Assert.NotNull(bobLastSamples);
                double energy = 0;
                foreach (float s in bobLastSamples!) energy += s * s;
                Assert.True(energy > 5.0, $"Decoded voice tone energy too low: {energy}");

                // Now Alice switches ActiveTransmitChannel to "squad-radio": Carol hears her despite 49 m distance!
                alice.ActiveTransmitChannel = "squad-radio";
                micA.FeedMicrophone(tone);
                for (int i = 0; i < 40; i++)
                {
                    alice.Update(); bob.Update(); carol.Update();
                    if (carolRadioFrames >= 4) break;
                    await Task.Delay(15);
                }
                Assert.True(carolRadioFrames >= 4, $"Carol expected >= 4 radio frames, got {carolRadioFrames}");

                // Check Blood /stats JSON reports active sessions, encrypted UDP sessions and distance culling.
                string stats = await http.GetStringAsync($"http://127.0.0.1:{wsPort}/stats");
                Assert.Contains("\"sessions\":3", stats);
                Assert.Contains("\"encryptedSessions\":2", stats);
                Assert.Contains("\"audioCulledDistance\":", stats);
            }
            finally
            {
                try { if (!proc.HasExited) proc.Kill(entireProcessTree: true); } catch { }
            }
        }

        [Fact]
        public async Task EndToEnd_AutoReconnectRestoresChannelsAfterServerRestart()
        {
            string? exe = FindVoiceServiceBinary();
            if (exe == null) return;

            int udpPort = GetFreeUdpPort();
            int wsPort = GetFreeTcpPort();
            const string secret = "reconnect-secret";

            Process StartServer() => Process.Start(new ProcessStartInfo(exe)
            {
                Arguments = $"--bind 127.0.0.1 --udp-port {udpPort} --ws-port {wsPort} --secret {secret} --require-tokens --require-udp-encryption",
                UseShellExecute = false,
                RedirectStandardOutput = true,
                RedirectStandardError = true,
                CreateNoWindow = true,
            })!;

            using var http = new HttpClient { Timeout = TimeSpan.FromSeconds(1) };
            async Task WaitHealthyAsync()
            {
                for (int i = 0; i < 40; i++)
                {
                    try
                    {
                        string body = await http.GetStringAsync($"http://127.0.0.1:{wsPort}/health");
                        if (body.Contains("ok")) return;
                    }
                    catch { await Task.Delay(50); }
                }
                Assert.Fail("Voice service /health did not respond");
            }

            Process? proc1 = StartServer();
            Process? proc2 = null;
            try
            {
                await WaitHealthyAsync();

                var micA = new VirtualMicBackend();
                var micB = new VirtualMicBackend();
                using var alice = new VoiceClient(micA);
                using var bob = new VoiceClient(micB);

                int bobReconnecting = 0, bobReconnected = 0;
                int aliceReconnecting = 0, aliceReconnected = 0;
                alice.Reconnecting += (_, _) => aliceReconnecting++;
                alice.Reconnected += _ => aliceReconnected++;
                bob.Reconnecting += (_, _) => bobReconnecting++;
                bob.Reconnected += _ => bobReconnected++;

                alice.Connect(new VoiceConnectionConfig
                {
                    UdpEndPoint = new IPEndPoint(IPAddress.Loopback, udpPort),
                    EncryptUdp = true,
                    AutoReconnect = true,
                    ReconnectInitialDelaySeconds = 0.25,
                    ConnectionTimeoutSeconds = 2.0,
                    Token = VoiceToken.Create(secret, "alice", "*"),
                    UserId = "alice",
                    DisplayName = "Alice",
                });
                bob.Connect(new VoiceConnectionConfig
                {
                    WebSocketUri = new Uri($"ws://127.0.0.1:{wsPort}/voice"),
                    PreferWebSocket = true,
                    AutoReconnect = true,
                    ReconnectInitialDelaySeconds = 0.25,
                    ConnectionTimeoutSeconds = 2.0,
                    Token = VoiceToken.Create(secret, "bob", "*"),
                    UserId = "bob",
                    DisplayName = "Bob",
                });
                alice.TransmissionMode = VoiceTransmissionMode.AlwaysOn;
                alice.JoinChannel("squad", VoiceChannelKind.Global);
                bob.JoinChannel("squad", VoiceChannelKind.Global);

                for (int i = 0; i < 60; i++)
                {
                    alice.Update(); bob.Update();
                    if (alice.IsConnected && bob.IsConnected && alice.Channels.Count == 1 && bob.Channels.Count == 1)
                        break;
                    await Task.Delay(20);
                }
                Assert.True(alice.IsConnected && alice.IsEncrypted && bob.IsConnected);

                // Kill server #1 and start fresh server #2 on the same ports.
                proc1.Kill(entireProcessTree: true);
                proc1.WaitForExit(2000);
                proc1.Dispose();
                proc1 = null;

                // Wait briefly so WebSocket drops and UDP hits timeout, then bring server #2 up.
                for (int i = 0; i < 15; i++)
                {
                    alice.Update(); bob.Update();
                    await Task.Delay(20);
                }

                proc2 = StartServer();
                await WaitHealthyAsync();

                int postRestartFrames = 0;
                bob.DecodedAudioReceived += (uid, _, _, _, _) =>
                {
                    if (uid == "alice" && bobReconnected > 0 && aliceReconnected > 0) postRestartFrames++;
                };

                // Pump until both clients automatically reconnect, re-key X25519, and rejoin "squad".
                for (int i = 0; i < 180; i++)
                {
                    alice.Update(); bob.Update();
                    if (aliceReconnected > 0 && bobReconnected > 0 &&
                        alice.IsConnected && alice.IsEncrypted && bob.IsConnected &&
                        alice.Channels.Count == 1 && bob.Channels.Count == 1)
                        break;
                    await Task.Delay(25);
                }
                Assert.True(aliceReconnecting > 0 && aliceReconnected > 0, $"Alice reconnect failed: trying={aliceReconnecting}, ok={aliceReconnected}");
                Assert.True(bobReconnecting > 0 && bobReconnected > 0, $"Bob reconnect failed: trying={bobReconnecting}, ok={bobReconnected}");
                Assert.True(alice.IsEncrypted, "Reconnected UDP client must establish fresh X25519 + AES-256-GCM keys");

                // Speak again after server restart and confirm audio flows automatically!
                float[] tone = new float[480 * 3];
                for (int i = 0; i < tone.Length; i++)
                    tone[i] = MathF.Sin(2f * MathF.PI * 520f * i / 24000f) * 0.5f;
                micA.FeedMicrophone(tone);
                for (int i = 0; i < 50; i++)
                {
                    alice.Update(); bob.Update();
                    if (postRestartFrames >= 3) break;
                    await Task.Delay(20);
                }
                Assert.True(postRestartFrames >= 3, $"Expected >= 3 frames after auto-reconnect, got {postRestartFrames}");
            }
            finally
            {
                try { if (proc1 != null && !proc1.HasExited) proc1.Kill(entireProcessTree: true); } catch { }
                proc1?.Dispose();
                try { if (proc2 != null && !proc2.HasExited) proc2.Kill(entireProcessTree: true); } catch { }
                proc2?.Dispose();
            }
        }
    }
}
