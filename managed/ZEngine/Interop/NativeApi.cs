using System.Runtime.InteropServices;

namespace ZEngine.Interop
{
    // Mirrors zengine::NativeApi in engine/include/zengine/Interop.h. Keep member order identical.
    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct NativeApi
    {
        public ulong Size;

        // application
        public delegate* unmanaged[Cdecl]<int, byte*, void> Log;
        public delegate* unmanaged[Cdecl]<void> Quit;

        // time
        public delegate* unmanaged[Cdecl]<float> TimeTime;
        public delegate* unmanaged[Cdecl]<float> TimeDeltaTime;
        public delegate* unmanaged[Cdecl]<float> TimeFixedDeltaTime;
        public delegate* unmanaged[Cdecl]<int> TimeFrameCount;
        public delegate* unmanaged[Cdecl]<float> TimeGetScale;
        public delegate* unmanaged[Cdecl]<float, void> TimeSetScale;

        // input
        public delegate* unmanaged[Cdecl]<int, int> InputKeyDown;
        public delegate* unmanaged[Cdecl]<int, int> InputKeyPressed;
        public delegate* unmanaged[Cdecl]<int, int> InputKeyReleased;
        public delegate* unmanaged[Cdecl]<int, int> InputMouseDown;
        public delegate* unmanaged[Cdecl]<int, int> InputMousePressed;
        public delegate* unmanaged[Cdecl]<int, int> InputMouseReleased;
        public delegate* unmanaged[Cdecl]<float*, void> InputMousePosition;
        public delegate* unmanaged[Cdecl]<float*, void> InputMouseDelta;
        public delegate* unmanaged[Cdecl]<float> InputMouseWheel;
        public delegate* unmanaged[Cdecl]<int*, void> ScreenSize;

        // game objects
        public delegate* unmanaged[Cdecl]<byte*, uint, uint> GoCreate;
        public delegate* unmanaged[Cdecl]<int, uint> GoCreatePrimitive;
        public delegate* unmanaged[Cdecl]<uint, void> GoDestroy;
        public delegate* unmanaged[Cdecl]<uint, int> GoExists;
        public delegate* unmanaged[Cdecl]<uint, byte*, int, int> GoGetName;
        public delegate* unmanaged[Cdecl]<uint, byte*, void> GoSetName;
        public delegate* unmanaged[Cdecl]<uint, byte*, int, int> GoGetTag;
        public delegate* unmanaged[Cdecl]<uint, byte*, void> GoSetTag;
        public delegate* unmanaged[Cdecl]<uint, int> GoGetLayer;
        public delegate* unmanaged[Cdecl]<uint, int, void> GoSetLayer;
        public delegate* unmanaged[Cdecl]<uint, int> GoGetActiveSelf;
        public delegate* unmanaged[Cdecl]<uint, int> GoGetActiveInHierarchy;
        public delegate* unmanaged[Cdecl]<uint, int, void> GoSetActive;
        public delegate* unmanaged[Cdecl]<byte*, uint> GoFind;
        public delegate* unmanaged[Cdecl]<byte*, uint> GoFindWithTag;
        public delegate* unmanaged[Cdecl]<uint, uint, uint> GoInstantiate;
        public delegate* unmanaged[Cdecl]<uint, int> GoComponentCount;
        public delegate* unmanaged[Cdecl]<uint, int, uint> GoComponentAt;
        public delegate* unmanaged[Cdecl]<uint, byte*, uint> GoAddComponent;
        public delegate* unmanaged[Cdecl]<uint, byte*, uint> GoAddScript;

        // components
        public delegate* unmanaged[Cdecl]<uint, byte*, int, int> CompGetType;
        public delegate* unmanaged[Cdecl]<uint, byte*, int, int> CompGetScriptType;
        public delegate* unmanaged[Cdecl]<uint, uint> CompGetGameObject;
        public delegate* unmanaged[Cdecl]<uint, void> CompDestroy;
        public delegate* unmanaged[Cdecl]<uint, int> CompGetEnabled;
        public delegate* unmanaged[Cdecl]<uint, int, void> CompSetEnabled;
        public delegate* unmanaged[Cdecl]<uint, byte*, float*, int> PropGetFloat;
        public delegate* unmanaged[Cdecl]<uint, byte*, float, int> PropSetFloat;
        public delegate* unmanaged[Cdecl]<uint, byte*, int*, int> PropGetInt;
        public delegate* unmanaged[Cdecl]<uint, byte*, int, int> PropSetInt;
        public delegate* unmanaged[Cdecl]<uint, byte*, int*, int> PropGetBool;
        public delegate* unmanaged[Cdecl]<uint, byte*, int, int> PropSetBool;
        public delegate* unmanaged[Cdecl]<uint, byte*, float*, int> PropGetVec3;
        public delegate* unmanaged[Cdecl]<uint, byte*, float*, int> PropSetVec3;
        public delegate* unmanaged[Cdecl]<uint, byte*, float*, int> PropGetColor;
        public delegate* unmanaged[Cdecl]<uint, byte*, float*, int> PropSetColor;
        public delegate* unmanaged[Cdecl]<uint, byte*, byte*, int, int> PropGetString;
        public delegate* unmanaged[Cdecl]<uint, byte*, byte*, int> PropSetString;

        // transform
        public delegate* unmanaged[Cdecl]<uint, float*, void> TfGetPosition;
        public delegate* unmanaged[Cdecl]<uint, float*, void> TfSetPosition;
        public delegate* unmanaged[Cdecl]<uint, float*, void> TfGetLocalPosition;
        public delegate* unmanaged[Cdecl]<uint, float*, void> TfSetLocalPosition;
        public delegate* unmanaged[Cdecl]<uint, float*, void> TfGetRotation;
        public delegate* unmanaged[Cdecl]<uint, float*, void> TfSetRotation;
        public delegate* unmanaged[Cdecl]<uint, float*, void> TfGetLocalRotation;
        public delegate* unmanaged[Cdecl]<uint, float*, void> TfSetLocalRotation;
        public delegate* unmanaged[Cdecl]<uint, float*, void> TfGetLocalScale;
        public delegate* unmanaged[Cdecl]<uint, float*, void> TfSetLocalScale;
        public delegate* unmanaged[Cdecl]<uint, float*, void> TfGetLossyScale;
        public delegate* unmanaged[Cdecl]<uint, uint> TfGetParent;
        public delegate* unmanaged[Cdecl]<uint, uint, int, void> TfSetParent;
        public delegate* unmanaged[Cdecl]<uint, int> TfChildCount;
        public delegate* unmanaged[Cdecl]<uint, int, uint> TfGetChild;
        public delegate* unmanaged[Cdecl]<uint, int> TfSiblingIndex;

        // scene
        public delegate* unmanaged[Cdecl]<byte*, void> SceneLoad;
        public delegate* unmanaged[Cdecl]<int> SceneObjectCount;
        public delegate* unmanaged[Cdecl]<int, uint> SceneObjectAt;

        // physics
        public delegate* unmanaged[Cdecl]<uint, float*, int> RbGetVelocity;
        public delegate* unmanaged[Cdecl]<uint, float*, int> RbSetVelocity;
        public delegate* unmanaged[Cdecl]<uint, float*, int> RbGetAngularVelocity;
        public delegate* unmanaged[Cdecl]<uint, float*, int> RbSetAngularVelocity;
        public delegate* unmanaged[Cdecl]<uint, float*, int, int> RbAddForce;
        public delegate* unmanaged[Cdecl]<uint, float*, int, int> RbAddTorque;
        public delegate* unmanaged[Cdecl]<float*, float*, float, float*, uint*, int> PhysRaycast;
        public delegate* unmanaged[Cdecl]<float*, void> PhysGetGravity;
        public delegate* unmanaged[Cdecl]<float*, void> PhysSetGravity;

        // audio
        public delegate* unmanaged[Cdecl]<uint, int> AudioPlay;
        public delegate* unmanaged[Cdecl]<uint, void> AudioStop;
        public delegate* unmanaged[Cdecl]<uint, int> AudioIsPlaying;

        // generic component methods
        public delegate* unmanaged[Cdecl]<uint, byte*, byte*, float, float*, int> CompCall;
        public delegate* unmanaged[Cdecl]<uint, byte*, byte*, int, int> CompQueryString;

        // UI
        public delegate* unmanaged[Cdecl]<int> UiPointerOver;

        // physics queries / character controller
        public delegate* unmanaged[Cdecl]<int, float*, float*, float*, float, float, int, int, float*, uint*, int, int> PhysQuery;
        public delegate* unmanaged[Cdecl]<uint, float*, int> CcMove;
        public delegate* unmanaged[Cdecl]<uint, int> CcIsGrounded;
        public delegate* unmanaged[Cdecl]<uint, float*, void> CcGetVelocity;

        // engine services
        public delegate* unmanaged[Cdecl]<byte*, byte*, byte*, float, float*, byte*, int, int> EngineCall;
        public delegate* unmanaged[Cdecl]<float*, float*, float*, float, void> DebugDrawLine;
        public delegate* unmanaged[Cdecl]<int, float> GamepadAxis;
        public delegate* unmanaged[Cdecl]<int, int> GamepadButton;
        public delegate* unmanaged[Cdecl]<int> GamepadConnected;
        public delegate* unmanaged[Cdecl]<int, byte*, byte*, float*, int, float*, byte*, int, int> EditorGui;
        public delegate* unmanaged[Cdecl]<float*, int, void> GizmoLines;
        public delegate* unmanaged[Cdecl]<byte*, byte*, int, int> HttpBegin;
        public delegate* unmanaged[Cdecl]<int, float*, int> HttpPoll;
        public delegate* unmanaged[Cdecl]<int, byte*, int, byte*, int, int> HttpResult;
        public delegate* unmanaged[Cdecl]<int, void> HttpRelease;
        public delegate* unmanaged[Cdecl]<byte*, int, int*, byte*, int, int> DecodeImage;
        public delegate* unmanaged[Cdecl]<int, byte*, byte*, int*, int, float*, int, void*, int, int*, int> ComputeCall;

        // transforms in bulk (ECS GameObject sync): 8 floats per object, laid out like LocalTransform
        public delegate* unmanaged[Cdecl]<uint*, int, float*, byte*, void> TfReadMany;
        public delegate* unmanaged[Cdecl]<uint*, int, float*, void> TfWriteMany;

        // ECS rendering: the instance batches of the scene (per batch "mesh\\0material\\0", four ints and 16 floats per
        // instance)
        public delegate* unmanaged[Cdecl]<byte*, int*, int, float*, void> RenderInstances;

        // 2D bodies (addressed by game object) and 2D queries
        public delegate* unmanaged[Cdecl]<uint, float*, int> Rb2dGetVelocity;
        public delegate* unmanaged[Cdecl]<uint, float*, void> Rb2dSetVelocity;
        public delegate* unmanaged[Cdecl]<uint, float, void> Rb2dSetAngularVelocity;
        public delegate* unmanaged[Cdecl]<uint, float*, float*, int, void> Rb2dAddForce;
        public delegate* unmanaged[Cdecl]<uint, float, int, void> Rb2dAddTorque;
        public delegate* unmanaged[Cdecl]<uint, float*, void> Rb2dMovePosition;
        public delegate* unmanaged[Cdecl]<uint, float, void> Rb2dMoveRotation;
        public delegate* unmanaged[Cdecl]<int, float*, int, int, float*, uint*, int, int> Phys2dQuery;

        // NavMeshAgent state (component id): 18 floats
        public delegate* unmanaged[Cdecl]<uint, float*, int> NavAgentState;
        public delegate* unmanaged[Cdecl]<uint, int, byte*, float, float*, int> AnimParam;
        // SkinnedMeshRenderer blend shapes and submeshes (component id, op, index, values, count, name, cap)
        public delegate* unmanaged[Cdecl]<uint, int, int, float*, int, byte*, int, int> BlendShapes;
        // Moved ECS instances: (batch, first, count) ranges, their matrices; 0 when a range is not in the batches
        public delegate* unmanaged[Cdecl]<int*, int, float*, int> MoveInstances;
        // The imported mesh of a SkinnedMeshRenderer (component id, what, start, buffer, count)
        public delegate* unmanaged[Cdecl]<uint, int, int, void*, int, int> MeshData;
        // SkinnedMeshRenderer deformer (component id, op, start, count, vertices, nodes, weights, positions, normals)
        public delegate* unmanaged[Cdecl]<uint, int, int, int, int*, int*, float*, float*, float*, int> Deformer;
        // Extended time getters/setters (op, value)
        public delegate* unmanaged[Cdecl]<int, float, float> TimeExtra;
        // Engine runtime flags (bit 0 = isPlaying, bit 1 = isEditor, bit 2 = isBatchMode)
        public delegate* unmanaged[Cdecl]<int> AppFlags;
        // Audio listener and mixer operations (op, name, value, result)
        public delegate* unmanaged[Cdecl]<int, byte*, float, float*, int> AudioMixer;
        // Navigation spatial queries (kind, p0, p1, maxDistance, areaMask, out, cap, status)
        public delegate* unmanaged[Cdecl]<int, float*, float*, float, int, float*, int, int*, int> NavQuery;
        // Navigation component operations (comp, op, flag, vec, out, cap, status)
        public delegate* unmanaged[Cdecl]<uint, int, int, float*, float*, int, int*, int> NavAgentOp;
        // Navigation area table (op, index, name, value)
        public delegate* unmanaged[Cdecl]<int, int, byte*, float*, int> NavArea;
        // AudioSource and listener pause operations (op, comp, name, value, pos, result)
        public delegate* unmanaged[Cdecl]<int, uint, byte*, float, float*, float*, int> AudioSourceOp;
        // 2D physics state and query operations (op, a, b, f, p, out)
        public delegate* unmanaged[Cdecl]<int, uint, uint, float, float*, float*, int> P2dOp;
        // Fast integer/bool runtime settings (op, value)
        public delegate* unmanaged[Cdecl]<int, int, int> RuntimeStateOp;
        // Sorting layer lookup (op, index, name, buf, cap)
        public delegate* unmanaged[Cdecl]<int, int, byte*, byte*, int, int> SortingLayerOp;
        // Direct UI operations (op, go, aux, p, out)
        public delegate* unmanaged[Cdecl]<int, uint, uint, float*, float*, int> UiOp;
        // Interned property key lookup (name -> key >= 0 or -1)
        public delegate* unmanaged[Cdecl]<byte*, int> PropKey;
        // Keyed component property read (comp, key, kind, out_f, out_i, buf, cap)
        public delegate* unmanaged[Cdecl]<uint, int, int, float*, int*, byte*, int, int> PropGetK;
        // Keyed component property write (comp, key, kind, val_f, val_i, s)
        public delegate* unmanaged[Cdecl]<uint, int, int, float*, int, byte*, int> PropSetK;
        // Interned service key lookup (name -> key >= 0 or -1)
        public delegate* unmanaged[Cdecl]<byte*, int> ServiceKey;
        // Keyed engine service call (key, a1, a2, f, result, sbuf, scap)
        public delegate* unmanaged[Cdecl]<int, byte*, byte*, float, float*, byte*, int, int> ServiceK;
        // Global shader state (op, name, v, tex, out)
        public delegate* unmanaged[Cdecl]<int, byte*, float*, byte*, float*, int> ShaderOp;
        // Scene manager operations (op, index, path, buf, cap)
        public delegate* unmanaged[Cdecl]<int, int, byte*, byte*, int, int> SceneOp;
        // Native Rust ECS bridge (op, world_id, a, b, name, in_ptr, in_len, out_ptr, out_cap)
        public delegate* unmanaged[Cdecl]<int, int, long, long, byte*, byte*, int, byte*, int, long> EcsOp;
        // Binary payload bridge (op, s1, s2, in_ptr, in_len, out_ptr, out_cap)
        public delegate* unmanaged[Cdecl]<int, byte*, byte*, byte*, int, byte*, int, int> BinaryOp;
    }

    // Mirrors zengine::ManagedApi. Filled in by NativeEntry.Initialize.
    [StructLayout(LayoutKind.Sequential)]
    internal unsafe struct ManagedApi
    {
        public ulong Size;
        public delegate* unmanaged[Cdecl]<uint, uint, byte*, nint> CreateScript;
        public delegate* unmanaged[Cdecl]<nint, byte*, void> ApplyFields;
        public delegate* unmanaged[Cdecl]<nint, int, int> Invoke;
        public delegate* unmanaged[Cdecl]<nint, void> DestroyScript;
        public delegate* unmanaged[Cdecl]<nint, byte*, int, int> GetFields;
        public delegate* unmanaged[Cdecl]<byte*, int> LoadScripts;
        public delegate* unmanaged[Cdecl]<void> UnloadScripts;
        public delegate* unmanaged[Cdecl]<byte*, byte*, byte*, int, int> CompileScripts;
        public delegate* unmanaged[Cdecl]<byte*, int, int> ListScriptTypes;
        public delegate* unmanaged[Cdecl]<byte*, byte*, int, int> DescribeType;
        public delegate* unmanaged[Cdecl]<void> Shutdown;
        public delegate* unmanaged[Cdecl]<nint, int, uint, float*, int> InvokeCollision;
        public delegate* unmanaged[Cdecl]<uint, int, float, int> InvokeEvent;
        public delegate* unmanaged[Cdecl]<byte*, byte*, int, int> CompileProject;
        public delegate* unmanaged[Cdecl]<byte*, byte*, int, int> TestCommand;
        public delegate* unmanaged[Cdecl]<byte*, byte*, int, int> Call;
        public delegate* unmanaged[Cdecl]<int, float, void> FrameUpdate;
        public delegate* unmanaged[Cdecl]<nint, int> MessageMask;
        public delegate* unmanaged[Cdecl]<uint, byte*, byte*, float, int, float, int> AnimationEvent;
        public delegate* unmanaged[Cdecl]<int, byte*, int, int> EditorTick;
        public delegate* unmanaged[Cdecl]<nint*, int, int, int> InvokeBatch;
        public delegate* unmanaged[Cdecl]<float*, int*, void> SyncFrameState;
    }
}
