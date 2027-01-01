using ZEngine;
using ZEnginePackages.Voice;

namespace ZEnginePackages.Voice.Samples
{
    /// <summary>
    /// Minimal demo wiring 3D proximity voice, a squad radio channel, PTT/VAD toggling, mute, deafen and mic switching.
    /// </summary>
    public sealed class VoiceDemoBehaviour : MonoBehaviour
    {
        public VoiceChatManager? voice;

        void Update()
        {
            if (voice == null) return;
            var client = voice.Client;

            // M: toggle self-mute, N: toggle deafen, T: toggle PTT vs VAD.
            if (Input.GetKeyDown(KeyCode.M))
            {
                client.InputMuted = !client.InputMuted;
                Debug.Log($"[Voice] InputMuted = {client.InputMuted}");
            }
            if (Input.GetKeyDown(KeyCode.N))
            {
                client.Deafened = !client.Deafened;
                Debug.Log($"[Voice] Deafened = {client.Deafened}");
            }
            if (Input.GetKeyDown(KeyCode.T))
            {
                voice.transmissionMode = voice.transmissionMode == VoiceTransmissionMode.PushToTalk
                    ? VoiceTransmissionMode.VoiceActivity
                    : VoiceTransmissionMode.PushToTalk;
                Debug.Log($"[Voice] Mode = {voice.transmissionMode}");
            }
        }
    }
}
