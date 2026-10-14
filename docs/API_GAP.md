# Разрыв C# API относительно Unity 6000.6.0f1

Файл сгенерирован сравнением поставляемой XML-документации публичного API Unity Editor 6000.6.0f1 (`Editor/Data/Managed/UnityEngine/*.xml`, `UnityEditor.xml`) со сборкой `PrismEngine.dll` (рефлексия по публичным типам и членам). Соответствие — по простому имени типа (суффикс `Attribute` отбрасывается) и имени члена без учёта перегрузок и пространства имён (`UnityEngine` → `PrismEngine`, `UnityEditor` → `PrismEditor`); поэтому цифры **оптимистичны**: совпадение имени не гарантирует совпадения сигнатур и поведения. Вложенные и обобщённые типы пропущены. Задачи по закрытию разрыва — раздел 4.27 `TZ.md`.

## Сводка

| Группа | Область | Типов (есть/всего) | Членов (есть/всего) |
|---|---|---|---|
| FR-API-01 | Математика и значимые типы | 13 / 29 | 212 / 597 |
| FR-API-02…04 | Объектная модель, жизненный цикл, сцены, утилиты ядра | 57 / 433 | 200 / 1301 |
| FR-API-05, 06 | Рендеринг: камеры, материалы, шейдеры, меши, текстуры, освещение, графический API | 16 / 456 | 80 / 4178 |
| FR-API-07 | Физика 3D | 20 / 79 | 87 / 750 |
| FR-API-08 | Физика 2D | 32 / 233 | 103 / 2288 |
| FR-API-09 | Анимация, Playables, Timeline | 19 / 113 | 91 / 1004 |
| FR-API-10 | Аудио | 8 / 67 | 28 / 333 |
| FR-API-11 | Частицы и VFX | 1 / 106 | 11 / 1026 |
| FR-API-12 | uGUI, IMGUI, текст, события | 11 / 80 | 69 / 729 |
| FR-API-13 | UI Toolkit (рантайм) | 72 / 437 | 133 / 2207 |
| FR-API-14 | Ввод и устройства | 7 / 25 | 137 / 546 |
| FR-API-15 | Навигация, XR, подсистемы | 8 / 99 | 64 / 693 |
| FR-API-16 | 2D-мир: спрайты, тайлмапы, ландшафт | 6 / 95 | 28 / 771 |
| FR-API-17 | Видео, сеть, загрузка ассетов, ресурсы | 7 / 70 | 15 / 443 |
| FR-API-18 | Jobs, Burst, Collections, Mathematics, профилирование | 2 / 350 | 1 / 5184 |
| FR-API-23 | Платформенные и вендорские API | 1 / 251 | 0 / 5322 |
| FR-API-19…22 | API редактора (UnityEditor) | 67 / 1553 | 389 / 9588 |
| | **Итого** | **347 / 4476** | **1648 / 36960** |

## FR-API-01 — Математика и значимые типы

Типов: 13 из 29; членов: 212 из 597.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `UnityEngine.Color` | 155 из 173 | HSVToRGB, LerpUnclamped, RGBToHSV, aliceBlue, antiqueWhite, aquamarine, azure, beige, bisque, blanchedAlmond, blueViolet, brown, burlywood, cadetBlue, chartreuse, chocolate, coral, cornflowerBlue, cornsilk, crimson, darkBlue, darkCyan, darkGoldenRod, darkGray, darkGreen, darkKhaki, darkMagenta, darkOliveGreen, darkOrange, darkOrchid, darkRed, darkSalmon, darkSeaGreen, darkSlateBlue, darkSlateGray, darkTurquoise, darkViolet, deepPink, deepSkyBlue, dimGray, dodgerBlue, firebrick, floralWhite, forestGreen, gainsboro, gamma, ghostWhite, gold, goldenRod, gray1, gray2, gray3, gray4, gray5, gray6, gray7, gray8, gray9, grayscale, greenYellow, … (+95) |
| `UnityEngine.Vector4` | 20 из 25 | Distance, Dot, Equals, Lerp, LerpUnclamped, Max, Min, MoveTowards, Normalize, Project, Scale, Set, magnitude, negativeInfinity, normalized, one, positiveInfinity, sqrMagnitude, this, zero |
| `UnityEngine.Vector2` | 16 из 32 | Angle, ClampMagnitude, LerpUnclamped, Max, Min, MoveTowards, Normalize, Perpendicular, Reflect, Scale, Set, SignedAngle, SmoothDamp, negativeInfinity, positiveInfinity, this |
| `UnityEngine.Mathf` | 14 из 53 | ClosestPowerOfTwo, CorrelatedColorTemperatureToRGB, FloatToHalf, GammaToLinearSpace, HalfToFloat, IsPowerOfTwo, LinearToGammaSpace, Log10, MoveTowardsAngle, NextPowerOfTwo, PerlinNoise, PerlinNoise1D, SmoothDamp, SmoothDampAngle |
| `UnityEngine.Matrix4x4` | 12 из 31 | Frustum, GetPosition, Inverse3DAffine, LookAt, Ortho, Perspective, SetTRS, TransformPlane, ValidTRS, decomposeProjection, determinant, this |
| `UnityEngine.Vector3Int` | 12 из 26 | CeilToInt, Clamp, Distance, Max, Min, Scale, Set, back, forward, magnitude, sqrMagnitude, this |
| `UnityEngine.Quaternion` | 10 из 27 | FromToRotation, Lerp, LerpUnclamped, Normalize, Set, SetFromToRotation, SetLookRotation, SlerpUnclamped, ToAngleAxis, this |
| `UnityEngine.Vector2Int` | 10 из 23 | CeilToInt, Clamp, Distance, Max, Min, Scale, Set, magnitude, sqrMagnitude, this |
| `UnityEngine.Vector3` | 10 из 41 | OrthoNormalize, RotateTowards, Set, SignedAngle, Slerp, SlerpUnclamped, SmoothDamp, negativeInfinity, positiveInfinity, this |
| `UnityEngine.Rect` | 7 из 21 | MinMaxRect, NormalizedToPoint, Overlaps, PointToNormalized, Set, max, min |
| `UnityEngine.Random` | 6 из 11 | ColorHSV, insideUnitCircle, onUnitCircle, rotation, rotationUniform, state |
| `UnityEngine.BoundsInt` | 3 из 19 | ClampToBounds, SetMinMax, center |
| `UnityEngine.Color32` | 3 из 8 | Lerp, LerpUnclamped, this |

### Типов нет

- `UnityEngine`: Bounds(14), EntityId(9), Gradient(12), GradientAlphaKey(2), GradientColorKey(2), GradientMode(3), Hash128(5), LayerMask(5), Plane(12), Pose(7), PropertyName(4), RangeInt(3), RectInt(21)
- `UnityEngine.BoundsInt`: PositionEnumerator(4)
- `UnityEngine.Random`: State
- `UnityEngine.RectInt`: PositionEnumerator(4)

## FR-API-02 — Объектная модель, жизненный цикл, сцены, утилиты ядра

Типов: 57 из 433; членов: 200 из 1301.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `UnityEngine.Device.SystemInfo` | 120 из 123 | GetCompatibleFormat, GetGraphicsFormat, GetRenderTextureSupportedMSAASampleCount, GetTiledRenderTargetStorageSize, IsFormatSupported, SupportsBlendingOnRenderTextureFormat, SupportsRandomWriteOnRenderTextureFormat, SupportsRenderTextureFormat, SupportsTextureFormat, SupportsTypedUAVShaderLoadStoreOnGraphicsFormat, SupportsVertexAttributeFormat, batteryLevel, batteryStatus, computeSubGroupSize, constantBufferOffsetAlignment, copyTextureSupport, deviceModel, deviceName, deviceType, deviceUniqueIdentifier, foveatedRenderingCaps, graphicsDeviceID, graphicsDeviceName, graphicsDeviceType, graphicsDeviceVendor, graphicsDeviceVendorID, graphicsDeviceVersion, graphicsMemorySize, graphicsMultiThreaded, graphicsShaderLevel, graphicsUVStartsAtTop, hasDynamicUniformArrayIndexingInFragmentShaders, hasHiddenSurfaceRemovalOnGPU, hasMipMaxLevel, hasTiledGPU, hdrDisplaySupportFlags, maxAnisotropyLevel, maxComputeBufferInputsCompute, maxComputeBufferInputsDomain, maxComputeBufferInputsFragment, maxComputeBufferInputsGeometry, maxComputeBufferInputsHull, maxComputeBufferInputsVertex, maxComputeWorkGroupSize, maxComputeWorkGroupSizeX, maxComputeWorkGroupSizeY, maxComputeWorkGroupSizeZ, maxConstantBufferSize, maxCubemapSize, maxGraphicsBufferSize, maxTexture3DSize, maxTextureArraySlices, maxTextureSize, maxTiledPixelStorageSize, npotSupport, operatingSystemFamily, processorFrequency, processorManufacturer, processorModel, processorType, … (+60) |
| `UnityEngine.Application` | 52 из 62 | CanStreamedLevelBeLoaded, CancelQuit, CaptureScreenshot, ExternalCall, ExternalEval, GetBuildTags, GetStackTraceLogType, GetStreamProgressForLevel, HasProLicense, HasUserAuthorization, IsPlaying, LoadLevel, LoadLevelAdditive, LoadLevelAdditiveAsync, LoadLevelAsync, OpenURL, RequestAdvertisingIdentifierAsync, RequestUserAuthorization, SetBuildTags, SetStackTraceLogType, Unload, UnloadLevel, absoluteURL, backgroundLoadingPriority, buildGUID, cloudProjectId, consoleLogPath, exitCancellationToken, genuine, genuineCheckAvailable, identifier, installMode, installerName, internetReachability, isConsolePlatform, isFocused, isLoadingLevel, isMobilePlatform, isShowingSplashScreen, levelCount, loadedLevel, loadedLevelName, platform, runInBackground, sandboxType, stackTraceLogType, streamedBytes, streamingAssetsPath, systemLanguage, temporaryCachePath, unityVersion, webSecurityEnabled |
| `UnityEngine.Device.Application` | 34 из 44 | CanStreamedLevelBeLoaded, GetBuildTags, GetStackTraceLogType, HasProLicense, HasUserAuthorization, IsPlaying, OpenURL, RequestAdvertisingIdentifierAsync, RequestUserAuthorization, SetBuildTags, SetStackTraceLogType, Unload, absoluteURL, backgroundLoadingPriority, buildGUID, cloudProjectId, consoleLogPath, exitCancellationToken, genuine, genuineCheckAvailable, identifier, installMode, installerName, internetReachability, isConsolePlatform, isFocused, isMobilePlatform, platform, runInBackground, sandboxType, streamingAssetsPath, systemLanguage, temporaryCachePath, unityVersion |
| `UnityEngine.Screen` | 22 из 26 | GetDisplayLayout, MoveMainWindowTo, SetMSAASamples, autorotateToLandscapeLeft, autorotateToLandscapeRight, autorotateToPortrait, autorotateToPortraitUpsideDown, brightness, currentBackbufferMSAASamples, currentResolution, cutouts, dpi, fullScreenMode, lockCursor, mainWindowDisplayInfo, mainWindowPosition, msaaSamples, orientation, resolutions, safeArea, showCursor, sleepTimeout |
| `UnityEngine.Device.Screen` | 20 из 24 | GetDisplayLayout, MoveMainWindowTo, SetMSAASamples, autorotateToLandscapeLeft, autorotateToLandscapeRight, autorotateToPortrait, autorotateToPortraitUpsideDown, brightness, currentBackbufferMSAASamples, currentResolution, cutouts, dpi, fullScreenMode, mainWindowDisplayInfo, mainWindowPosition, msaaSamples, orientation, resolutions, safeArea, sleepTimeout |
| `UnityEngine.Time` | 20 из 26 | captureDeltaTime, captureDeltaTimeRational, captureFramerate, fixedTime, fixedTimeAsDouble, fixedUnscaledDeltaTime, fixedUnscaledTime, fixedUnscaledTimeAsDouble, inFixedTimeStep, maximumDeltaTime, maximumParticleDeltaTime, realtimeSinceStartup, realtimeSinceStartupAsDouble, smoothDeltaTime, timeAsDouble, timeAsRational, timeSinceLevelLoad, timeSinceLevelLoadAsDouble, unscaledTime, unscaledTimeAsDouble |
| `UnityEngine.Transform` | 20 из 48 | DetachChildren, GetLocalPositionAndRotation, GetPositionAndRotation, InverseTransformDirections, InverseTransformPoints, InverseTransformVectors, IsChildOf, SetAsFirstSibling, SetAsLastSibling, SetLocalPositionAndRotation, SetPositionAndRotation, SetSiblingIndex, TransformDirections, TransformPoints, TransformVectors, hasChanged, hierarchyCapacity, hierarchyCount, localToWorldMatrix, worldToLocalMatrix |
| `UnityEngine.WSA.Tile` | 19 из 19 | CreateOrUpdateSecondary, Delete, DeleteSecondary, Exists, GetSecondaries, GetSecondary, GetTemplate, PeriodicBadgeUpdate, PeriodicUpdate, RemoveBadge, StopPeriodicBadgeUpdate, StopPeriodicUpdate, Update, UpdateBadgeImage, UpdateBadgeNumber, exists, hasUserConsent, id, main |
| `UnityEngine.GameObject` | 16 из 33 | BroadcastMessage, FindGameObjectsWithTag, GetComponentAtIndex, GetComponentCount, GetComponentIndex, GetComponentsInChildren, GetComponentsInParent, GetScene, InstantiateGameObjects, IsDestroying, SendMessageUpwards, SetGameObjectsActive, isStatic, scene, sceneCullingMask, transformHandle |
| `UnityEngine.SceneManagement.SceneManager` | 16 из 19 | CreateScene, GetAllScenes, GetSceneAt, GetSceneByBuildIndex, GetSceneByLoadableSceneId, GetSceneByName, GetSceneByPath, LoadSceneAsync, MergeScenes, MoveGameObjectToScene, MoveGameObjectsToScene, SetActiveScene, UnloadScene, UnloadSceneAsync, loadedSceneCount, sceneCount |
| `UnityEngine.Debug` | 13 из 23 | AssertFormat, Break, CheckIntegrity, ClearDeveloperConsole, ExtractStackTraceNoAlloc, IsValidationLevelEnabled, LogAssertion, LogAssertionFormat, RetrieveStartupLogs, developerConsoleEnabled, developerConsoleVisible, isDebugBuild, unityLogger |
| `UnityEngine.MonoBehaviour` | 8 из 13 | CancelInvoke, InvokeRepeating, IsInvoking, destroyCancellationToken, didAwake, didStart, runInEditMode, useGUILayout |
| `UnityEngine.Object` | 8 из 17 | DontDestroyOnLoad, FindAnyObjectByType, FindObjectOfType, FindObjectsOfType, FindObjectsOfTypeAll, GetEntityId, InstantiateAsync, hideFlags |
| `UnityEngine.Component` | 7 из 16 | BroadcastMessage, GetComponentIndex, GetComponentsInChildren, GetComponentsInParent, SendMessage, SendMessageUpwards, transformHandle |
| `UnityEngine.SceneManagement.Scene` | 7 из 11 | GetRootGameObjects, handle, isDirty, isLoaded, isSubScene, loadableSceneId, rootCount |
| `UnityEngine.Gizmos` | 6 из 18 | CalculateLOD, DrawGUITexture, DrawMesh, DrawWireMesh, exposure, probeSize |
| `UnityEngine.WSA.Application` | 6 из 6 | InvokeOnAppThread, InvokeOnUIThread, RunningOnAppThread, RunningOnUIThread, advertisingIdentifier, arguments |
| `UnityEngine.TextAsset` | 3 из 5 | GetData, ToString, dataSize |
| `UnityEngine.Assertions.Assert` | 2 из 9 | AreNotApproximatelyEqual, raiseExceptions |
| `UnityEngine.PropertyAttribute` | 1 из 2 | applyToCollection |
| `UnityEngine.Windows.Input` | 1 из 1 | ForwardRawInput |
| `UnityEngine.WSA.Cursor` | 1 из 1 | SetCustomCursor |

### Типов нет

- `Unity.AI.Navigation.LowLevel`: NavLocation, NavNode, NavNodeType, NavQueryBuffer, NavQueryStatus, NavWorld
- `Unity.IntegerTime`: DiscreteTime(9), DiscreteTimeTimeExtensions(6), RationalTime(3), RationalTimeExtensions(7)
- `Unity.IntegerTime.RationalTime`: TicksPerSecond(16)
- `Unity.Multiplayer`: MultiplayerRole(2), MultiplayerRoleFlags(3), MultiplayerRoleRestrictedAttribute, MultiplayerRolesManager(3)
- `Unity.Multiplayer.PlayMode`: CurrentPlayer(3)
- `UnityEngine`: AddComponentMenu(1), ApplicationMemoryUsage(5), ApplicationMemoryUsageChange(1), AssemblyExtension(1), AssemblyIsEditorAssembly, AsyncInstantiateOperation(6), BeforeRenderOrderAttribute(1), ContextMenu, ContextMenuItemAttribute(2), CreateAssetMenuAttribute(3), CustomYieldInstruction(1), D3DHDRDisplayBitDepth(2), DelayedAttribute, DelegateAutoCleanup(1), DictionaryDisplayAttribute(4), DictionaryDisplayForTypeAttribute(1), DictionaryIgnoredEntries(2), DictionaryLayout(3), DurationUnit(2), EnumButtonsAttribute(1), ExcludeFromObjectFactoryAttribute, ExcludeFromPresetAttribute, ExposedPropertyResolver, ExpressionEvaluator(1), FileIdentifierType(3), FindObjectsInactive(2), FindObjectsSortMode(2), HashUnsafeUtilities(1), HashUtilities(4), HelpURLAttribute(1), HideFlags(9), HideInCallstackAttribute, IExposedPropertyTable(3), ILogHandler(2), ILogger(9), ISerializationCallbackReceiver(2), IconAttribute(1), ImageEffectAfterScale, ImageEffectAllowedInSceneView, ImageEffectOpaque, ImageEffectTransformsToLDR, ImageEffectUsesCommandBuffer, InspectorNameAttribute(1), InspectorOrderAttribute, InspectorSort, InspectorSortDirection, InstantiateParameters(4), IntegrityCheckLevel(3), JNINativeMethod(3), JsonUtility(3), LocalizationAsset(4), LogOption(2), Logger(9), MakeSerializableAttribute, NonReorderableAttribute, OperatingSystemFamily(4), PlayMode(2), PlayerPrefsException, PreferBinarySerialization, PropertyCollectionAttribute, QueueMode(2), ReplacementComponentAttribute(2), RuntimePlatform(32), ScreenOrientation(5), ScriptableObject(1), SelectionBaseAttribute, SendMessageOptions(2), SerializeReference, SleepTimeout(2), SnapAxis(5), Snapping(1), StackTraceLogType(3), StandaloneRenderResize(2), TagHandle(1), ThreadPriority(4), TransformHandle(49), TypeTreeStoreManager(2), UnityAPICompatibilityVersionAttribute(1), VRTextureUsage(4), ValidationLevel(4), WaitForSecondsRealtime(1), WaitTimeoutMode(2)
- `UnityEngine.Application`: AdvertisingIdentifierCallback, LogCallback, LowMemoryCallback, MemoryUsageChangedCallback
- `UnityEngine.Assemblies`: CurrentAssemblies(3)
- `UnityEngine.Assertions.Comparers`: FloatComparer(4)
- `UnityEngine.Assertions.Must`: MustExtensions(8)
- `UnityEngine.Categorization`: CategoryInfoAttribute, ElementInfoAttribute, InfoAttribute(3)
- `UnityEngine.Debug`: StartupLog(3)
- `UnityEngine.DedicatedServer`: Arguments(7)
- `UnityEngine.DedicatedServer.Arguments`: ArgumentErrorPolicy(3)
- `UnityEngine.Diagnostics`: ForcedCrashCategory(5), Utils(5)
- `UnityEngine.Events`: PersistentListenerMode(7), UnityAction, UnityAction_2, UnityAction_3, UnityAction_4, UnityEvent(3), UnityEventBase(7), UnityEventCallState(3)
- `UnityEngine.Experimental.Animations`: AnimationPlayableOutputExtensions(4), AnimationStreamSource(2)
- `UnityEngine.Experimental.Audio`: AudioSampleProvider(19)
- `UnityEngine.Experimental.Audio.AudioSampleProvider`: ConsumeSampleFramesNativeFunction, SampleFramesEventNativeFunction, SampleFramesHandler
- `UnityEngine.Experimental.Playables`: CameraPlayable(1), MaterialEffectPlayable(1), TextureMixerPlayable(1), TexturePlayableBinding(1), TexturePlayableOutput(1)
- `UnityEngine.Experimental.Video`: VideoClipPlayable(1), VideoPlayerExtensions(1)
- `UnityEngine.Identifiers`: Identifiers(2)
- `UnityEngine.Jobs`: IJobParallelForTransform(1), IJobParallelForTransformExtensions(7), TransformAccess(12), TransformAccessArray(12)
- `UnityEngine.LowLevel`: PlayerLoop(3), PlayerLoopSystem(5)
- `UnityEngine.LowLevelPhysics`: BoxGeometry(2), CapsuleGeometry(3), ConvexMeshGeometry(3), GeometryHolder(3), GeometryType(7), IGeometry(1), ImmediateContact(3), ImmediatePhysics(1), ImmediateTransform(2), SphereGeometry(2), TerrainGeometry(1), TriangleMeshGeometry(3)
- `UnityEngine.Lumin`: UsesLuminPlatformLevelAttribute, UsesLuminPrivilegeAttribute
- `UnityEngine.PlayerLoop`: EarlyUpdate, FixedUpdate, Initialization, PostLateUpdate, PreLateUpdate, PreUpdate, TimeUpdate, Update
- `UnityEngine.PlayerLoop.EarlyUpdate`: ARCoreUpdate, AnalyticsCoreStatsUpdate, ClearIntermediateRenderers, ClearLines, DeliverIosPlatformEvents, DispatchEventQueueEvents, ExecuteMainThreadJobs, GpuTimestamp, InsightsUpdate, PerformanceAnalyticsUpdate, Physics2DEarlyUpdate, PhysicsResetInterpolatedTransformPosition, PlayerCleanupCachedData, PollHtcsPlayerConnection, PollPlayerConnection, PresentBeforeUpdate, ProcessMouseInWindow, ProcessRemoteInput, RendererNotifyInvisible, ResetFrameStatsAfterPresent, ScriptRunDelayedStartupFrame, SpriteAtlasManagerUpdate, TilemapRendererEarlyUpdate, UnityWebRequestUpdate, UpdateAsyncInstantiate, UpdateAsyncReadbackManager, UpdateCanvasRectTransform, UpdateContentLoading, UpdateInputManager, UpdateKinect, UpdateMainGameViewRect, UpdatePreloading, UpdateStreamingManager, UpdateTextureStreamingManager, XRUpdate
- `UnityEngine.PlayerLoop.FixedUpdate`: AudioFixedUpdate, ClearLines, DirectorFixedSampleTime, DirectorFixedUpdate, DirectorFixedUpdatePostPhysics, LegacyFixedAnimationUpdate, NewInputFixedUpdate, Physics2DFixedUpdate, PhysicsFixedUpdate, ScriptRunBehaviourFixedUpdate, ScriptRunDelayedFixedFrameRate, XRFixedUpdate
- `UnityEngine.PlayerLoop.Initialization`: AsyncUploadTimeSlicedUpdate, DirectorSampleTime, ProfilerStartFrame, SynchronizeInputs, SynchronizeState, UpdateCameraMotionVectors, XREarlyUpdate
- `UnityEngine.PlayerLoop.PostLateUpdate`: AccessibilityLateUpdate, BatchModeUpdate, ClearImmediateRenderers, DirectorLateUpdate, DirectorRenderImage, EndGraphicsJobsAfterScriptLateUpdate, EnlightenRuntimeUpdate, ExecuteGameCenterCallbacks, FinishFrameRendering, GUIClearEvents, InputEndFrame, MemoryFrameMaintenance, ParticleSystemEndUpdateAll, PhysicsSkinnedClothBeginUpdate, PhysicsSkinnedClothFinishUpdate, PlayerEmitCanvasGeometry, PlayerSendFrameComplete, PlayerSendFramePostPresent, PlayerSendFrameStarted, PlayerUpdateCanvases, PresentAfterDraw, ProcessWebSendMessages, ProfilerEndFrame, ProfilerSynchronizeStats, ResetInputAxis, ScriptRunDelayedDynamicFrameRate, ShaderHandleErrors, SortingGroupsUpdate, ThreadedLoadingDebug, TriggerEndOfFrameCallbacks, UpdateAllRenderers, UpdateAllSkinnedMeshes, UpdateAudio, UpdateCanvasRectTransform, UpdateCaptureScreenshot, UpdateCustomRenderTextures, UpdateLightProbeProxyVolumes, UpdateRectTransform, UpdateResolution, UpdateSubstance, UpdateVideo, UpdateVideoTextures, XRPostLateUpdate, XRPostPresent, XRPreEndFrame
- `UnityEngine.PlayerLoop.PreLateUpdate`: AIUpdatePostScript, AccessibilityUpdate, ConstraintManagerUpdate, DirectorDeferredEvaluate, DirectorUpdateAnimationBegin, DirectorUpdateAnimationEnd, EndGraphicsJobsAfterScriptUpdate, LegacyAnimationUpdate, ParticleSystemBeginUpdateAll, Physics2DLateUpdate, PhysicsLateUpdate, ScriptRunBehaviourLateUpdate, UIElementsUpdatePanels, UpdateMasterServerInterface, UpdateNetworkManager
- `UnityEngine.PlayerLoop.PreUpdate`: AIUpdate, CheckTexFieldInput, IMGUISendQueuedEvents, NewInputUpdate, Physics2DUpdate, PhysicsUpdate, SendMouseEvents, UpdateVideo, WindUpdate
- `UnityEngine.PlayerLoop.TimeUpdate`: WaitForLastPresentationAndUpdateTime
- `UnityEngine.PlayerLoop.Update`: DirectorUpdate, ScriptRunBehaviourUpdate, ScriptRunDelayedDynamicFrameRate, ScriptRunDelayedTasks
- `UnityEngine.Pool`: CollectionPool_2(2)
- `UnityEngine.SceneManagement`: CreateSceneParameters(1), LoadSceneMode(2), LoadSceneParameters(2), LocalPhysicsMode(3), SceneHandle(6), SceneManagerAPI(6), SceneUtility(2), UnloadSceneOptions(2)
- `UnityEngine.Scripting`: GarbageCollector(4), PreserveAttribute
- `UnityEngine.Scripting.GarbageCollector`: Mode(3)
- `UnityEngine.Search`: SearchContextAttribute(4), SearchViewFlags(24)
- `UnityEngine.SearchService`: ObjectSelectorHandlerWithLabelsAttribute(2), ObjectSelectorHandlerWithTagsAttribute(1)
- `UnityEngine.Serialization`: FormerlySerializedAsAttribute(1), ManagedReferenceUtility(6)
- `UnityEngine.TestTools`: Coverage(6), CoveredMethodStats(3), CoveredSequencePoint(6), ExcludeFromCoverageAttribute
- `UnityEngine.TransformHandle`: DirectChildrenEnumerable(1), DirectChildrenEnumerator(3), SubhierarchyEnumerable(1), SubhierarchyEnumerator(3)
- `UnityEngine.TypeTreeStoreManager`: SourceHandle
- `UnityEngine.WSA`: AppCallbackItem, Folder, Launcher(3), SecondaryTileData(18), TileForegroundText, TileTemplate, Toast(8), ToastTemplate, WindowActivated, WindowActivationState(3), WindowSizeChanged
- `UnityEngine.Windows`: CrashReporting(1), Crypto(2), Directory(6), File(4), LicenseInformation(2)
- `UnityEngine.Windows.Speech`: ConfidenceLevel(4), DictationCompletionCause(7), DictationRecognizer(6), DictationTopicConstraint(3), GrammarRecognizer(1), KeywordRecognizer(1), PhraseRecognitionSystem(4), PhraseRecognizedEventArgs(5), PhraseRecognizer(4), SemanticMeaning(2), SpeechError(8), SpeechSystemStatus(3)
- `UnityEngine.Windows.Speech.DictationRecognizer`: DictationCompletedDelegate, DictationErrorHandler, DictationHypothesisDelegate, DictationResultDelegate
- `UnityEngine.Windows.Speech.PhraseRecognitionSystem`: ErrorDelegate, StatusDelegate
- `UnityEngine.Windows.Speech.PhraseRecognizer`: PhraseRecognizedDelegate
- `UnityEngine.Windows.WebCam`: CameraParameters(5), CapturePixelFormat(4), PhotoCapture(7), PhotoCaptureFileOutputFormat(2), PhotoCaptureFrame(9), VideoCapture(10), WebCam(1), WebCamMode(3)
- `UnityEngine.Windows.WebCam.PhotoCapture`: CaptureResultType(2), OnCaptureResourceCreatedCallback, OnCapturedToDiskCallback, OnCapturedToMemoryCallback, OnPhotoModeStartedCallback, OnPhotoModeStoppedCallback, PhotoCaptureResult(3)
- `UnityEngine.Windows.WebCam.VideoCapture`: AudioState(4), CaptureResultType(2), OnStartedRecordingVideoCallback, OnStoppedRecordingVideoCallback, OnVideoCaptureResourceCreatedCallback, OnVideoModeStartedCallback, OnVideoModeStoppedCallback, VideoCaptureResult(3)

## FR-API-05 — Рендеринг: камеры, материалы, шейдеры, меши, текстуры, освещение, графический API

Типов: 16 из 456; членов: 80 из 4178.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `UnityEngine.SystemInfo` | 126 из 129 | GetCompatibleFormat, GetGraphicsFormat, GetRenderTextureSupportedMSAASampleCount, GetTiledRenderTargetStorageSize, IsFormatSupported, SupportsBlendingOnRenderTextureFormat, SupportsRandomWriteOnRenderTextureFormat, SupportsRenderTextureFormat, SupportsTextureFormat, SupportsTypedUAVShaderLoadStoreOnGraphicsFormat, SupportsVertexAttributeFormat, batteryLevel, batteryStatus, computeSubGroupSize, constantBufferOffsetAlignment, copyTextureSupport, deviceModel, deviceName, deviceType, deviceUniqueIdentifier, foveatedRenderingCaps, graphicsDeviceID, graphicsDeviceName, graphicsDeviceType, graphicsDeviceVendor, graphicsDeviceVendorID, graphicsDeviceVersion, graphicsMemorySize, graphicsMultiThreaded, graphicsShaderLevel, graphicsUVStartsAtTop, hasDynamicUniformArrayIndexingInFragmentShaders, hasHiddenSurfaceRemovalOnGPU, hasMipMaxLevel, hasTiledGPU, hdrDisplaySupportFlags, maxAnisotropyLevel, maxComputeBufferInputsCompute, maxComputeBufferInputsDomain, maxComputeBufferInputsFragment, maxComputeBufferInputsGeometry, maxComputeBufferInputsHull, maxComputeBufferInputsVertex, maxComputeWorkGroupSize, maxComputeWorkGroupSizeX, maxComputeWorkGroupSizeY, maxComputeWorkGroupSizeZ, maxConstantBufferSize, maxCubemapSize, maxGraphicsBufferSize, maxTexture3DSize, maxTextureArraySlices, maxTextureSize, maxTiledPixelStorageSize, minConstantBufferOffsetAlignment, npotSupport, operatingSystemFamily, processorFrequency, processorManufacturer, processorModel, … (+66) |
| `UnityEngine.Camera` | 120 из 128 | AddCommandBuffer, AddCommandBufferAsync, CalculateFrustumCorners, CalculateObliqueMatrix, CalculateProjectionMatrixFromPhysicalProperties, CopyFrom, CopyStereoDeviceProjectionMatrixToNonJittered, FieldOfViewToFocalLength, FocalLengthToFieldOfView, GetAllCameras, GetCommandBuffers, GetGateFittedFieldOfView, GetGateFittedLensShift, GetStereoNonJitteredProjectionMatrix, GetStereoProjectionMatrix, GetStereoViewMatrix, HorizontalToVerticalFieldOfView, RemoveAllCommandBuffers, RemoveCommandBuffer, RemoveCommandBuffers, Render, RenderToCubemap, RenderWithShader, Reset, ResetAspect, ResetCullingMatrix, ResetFieldOfView, ResetProjectionMatrix, ResetReplacementShader, ResetStereoProjectionMatrices, ResetStereoViewMatrices, ResetTransparencySortSettings, ResetWorldToCameraMatrix, ScreenPointToRay, ScreenToViewportPoint, ScreenToWorldPoint, SetReplacementShader, SetStereoProjectionMatrix, SetStereoViewMatrix, SetTargetBuffers, SubmitRenderRequest, TryGetCullingParameters, VerticalToHorizontalFieldOfView, ViewportPointToRay, ViewportToScreenPoint, ViewportToWorldPoint, WorldToScreenPoint, WorldToViewportPoint, activeTexture, actualRenderingPath, allCameras, allCamerasCount, allowDynamicResolution, allowHDR, allowMSAA, anamorphism, aperture, areVRStereoViewMatricesWithinSingleCullTolerance, aspect, barrelClipping, … (+60) |
| `UnityEngine.Mesh` | 92 из 104 | AcquireReadOnlyMeshData, AddBlendShapeFrame, AllocateWritableMeshData, ApplyAndDisposeWritableMeshData, ClearBlendShapes, CombineMeshes, GetAllBoneWeights, GetBaseVertex, GetBindposes, GetBlendShapeBuffer, GetBlendShapeBufferRange, GetBlendShapeFrameCount, GetBlendShapeFrameVertices, GetBlendShapeFrameWeight, GetBlendShapeIndex, GetBlendShapeName, GetBoneWeightBuffer, GetBoneWeights, GetBonesPerVertex, GetColors, GetIndexBuffer, GetIndexCount, GetIndexStart, GetIndices, GetLod, GetLods, GetNativeIndexBufferPtr, GetNativeVertexBufferPtr, GetNormals, GetSubMesh, GetTangents, GetTopology, GetTriangles, GetUVDistributionMetric, GetUVs, GetVertexAttribute, GetVertexAttributeDimension, GetVertexAttributeFormat, GetVertexAttributeOffset, GetVertexAttributeStream, GetVertexAttributes, GetVertexBuffer, GetVertexBufferStride, GetVertices, HasVertexAttribute, MarkDynamic, MarkModified, Optimize, OptimizeIndexBuffers, OptimizeReorderVertexBuffer, RecalculateTangents, RecalculateUVDistributionMetric, RecalculateUVDistributionMetrics, SetBindposes, SetBoneWeights, SetColors, SetIndexBufferData, SetIndexBufferParams, SetIndices, SetLod, … (+32) |
| `UnityEngine.Material` | 78 из 81 | ApplyPropertyOverride, ComputeCRC, CopyMatchingPropertiesFromMaterial, CopyPropertiesFromMaterial, DisableKeyword, EnableKeyword, FindPass, GetBuffer, GetColor, GetColorArray, GetConstantBuffer, GetFloat, GetFloatArray, GetInt, GetInteger, GetMatrix, GetMatrixArray, GetPassName, GetPropertyNames, GetShaderPassEnabled, GetTag, GetTexture, GetTextureOffset, GetTexturePropertyNameIDs, GetTexturePropertyNames, GetTextureScale, GetVector, GetVectorArray, HasBuffer, HasColor, HasConstantBuffer, HasFloat, HasInt, HasInteger, HasMatrix, HasProperty, HasTexture, HasVector, IsChildOf, IsKeywordEnabled, IsPropertyLocked, IsPropertyLockedByAncestor, IsPropertyOverriden, Lerp, RevertAllPropertyOverrides, RevertPropertyOverride, SetBuffer, SetColor, SetColorArray, SetConstantBuffer, SetFloat, SetFloatArray, SetInt, SetInteger, SetKeyword, SetMatrix, SetMatrixArray, SetOverrideTag, SetPass, SetPropertyLock, … (+18) |
| `UnityEngine.QualitySettings` | 68 из 69 | DecreaseLevel, ForEach, GetActiveQualityLevelsForPlatform, GetActiveQualityLevelsForPlatformCount, GetAllRenderPipelineAssetsForPlatform, GetQualityLevel, GetQualitySettings, GetRenderPipelineAssetAt, GetRenderPipelineAssetsForPlatform, GetTextureMipmapLimitSettings, IncreaseLevel, IsPlatformIncluded, SetLODSettings, SetQualityLevel, SetTextureMipmapLimitSettings, TryExcludePlatformAt, TryIncludePlatformAt, activeColorSpace, anisotropicFiltering, antiAliasing, asyncUploadBufferSize, asyncUploadPersistentBuffer, asyncUploadTimeSlice, billboardsFaceCameraPosition, count, desiredColorSpace, enableLODCrossFade, globalTextureMipmapLimit, lodBias, masterTextureLimit, maxQueuedFrames, maximumLODLevel, meshLodThreshold, names, particleRaycastBudget, pixelLightCount, realtimeGICPUUsage, realtimeReflectionProbes, renderPipeline, resolutionScalingFixedDPIFactor, shadowCascade2Split, shadowCascade4Split, shadowCascades, shadowDistance, shadowNearPlaneOffset, shadowProjection, shadowResolution, shadowmaskMode, shadows, skinWeights, softParticles, softVegetation, streamingMipmapsActive, streamingMipmapsAddAllCameras, streamingMipmapsMaxFileIORequests, streamingMipmapsMaxLevelReduction, streamingMipmapsMemoryBudget, streamingMipmapsRenderersPerFrame, terrainBasemapDistance, terrainBillboardStart, … (+8) |
| `UnityEngine.Shader` | 56 из 63 | Find, FindPassTagValue, FindPropertyIndex, FindSubshaderTagValue, FindTextureStack, GetDependency, GetGlobalColor, GetGlobalFloat, GetGlobalFloatArray, GetGlobalInt, GetGlobalInteger, GetGlobalMatrix, GetGlobalMatrixArray, GetGlobalTexture, GetGlobalVector, GetGlobalVectorArray, GetPassCountInSubshader, GetPropertyAttributes, GetPropertyCount, GetPropertyDefaultFloatValue, GetPropertyDefaultIntValue, GetPropertyDefaultVectorValue, GetPropertyDescription, GetPropertyFlags, GetPropertyName, GetPropertyNameId, GetPropertyRangeLimits, GetPropertyTextureDefaultName, GetPropertyTextureDimension, GetPropertyType, PropertyIDToName, PropertyToID, SetGlobalBuffer, SetGlobalConstantBuffer, SetGlobalFloatArray, SetGlobalInteger, SetGlobalMatrix, SetGlobalMatrixArray, SetGlobalRayTracingAccelerationStructure, SetGlobalTexture, SetGlobalVectorArray, SetKeyword, TryConvertPropertyIDToName, WarmupAllShaders, enabledGlobalKeywords, globalKeywords, globalMaximumLOD, globalRenderPipeline, globalShaderHardwareTier, isSupported, keywordSpace, maximumChunksOverride, maximumLOD, passCount, renderQueue, subshaderCount |
| `UnityEngine.Light` | 44 из 50 | AddCommandBuffer, AddCommandBufferAsync, GetCommandBuffers, RemoveAllCommandBuffers, RemoveCommandBuffer, RemoveCommandBuffers, Reset, SetLightDirty, areaSize, bakingOutput, bounceIntensity, boundingSphereOverride, colorTemperature, commandBufferCount, cookie, cookieSize2D, cullingMask, dilatedRange, enableSpotReflector, flare, forceVisible, innerSpotAngle, isBaked, layerShadowCullDistances, lightShadowCasterMode, lightUnit, lightmapBakeType, luxAtDistance, renderMode, renderingLayerMask, shadowAngle, shadowBias, shadowCustomResolution, shadowMatrixOverride, shadowNearPlane, shadowNormalBias, shadowResolution, shadowStrength, shape, shapeRadius, useBoundingSphereOverride, useColorTemperature, useShadowMatrixOverride, useViewFrustumForShadowCasterCull |
| `UnityEngine.MaterialPropertyBlock` | 25 из 36 | CopyProbeOcclusionArrayFrom, CopySHCoefficientArraysFrom, GetFloatArray, GetInt, GetInteger, GetMatrix, GetMatrixArray, GetTexture, GetVectorArray, HasBuffer, HasColor, HasConstantBuffer, HasFloat, HasInt, HasInteger, HasMatrix, HasTexture, HasVector, SetBuffer, SetConstantBuffer, SetFloatArray, SetInteger, SetMatrix, SetMatrixArray, SetVectorArray |
| `UnityEngine.ComputeShader` | 15 из 27 | DisableKeyword, DispatchIndirect, EnableKeyword, IsKeywordEnabled, IsSupported, SetConstantBuffer, SetKeyword, SetMatrixArray, SetRayTracingAccelerationStructure, SetTexture, SetTextureFromGlobal, SetVectorArray, enabledKeywords, keywordSpace, shaderKeywords |
| `UnityEngine.MeshRenderer` | 9 из 9 | GetShaderUserValue, SetShaderUserValue, additionalVertexStreams, enlightenVertexStream, globalIlluminationMeshLod, receiveGI, scaleInLightmap, stitchLightmapSeams, subMeshStartIndex |
| `UnityEngine.ComputeBuffer` | 6 из 12 | BeginWrite, CopyCount, EndWrite, GetNativeBufferPtr, SetCounterValue, name |
| `UnityEngine.LightType` | 5 из 8 | Box, Disc, Pyramid, Rectangle, Tube |
| `UnityEngine.Experimental.GlobalIllumination.LightType` | 4 из 7 | Disc, Rectangle, SpotBoxShape, SpotPyramidShape |
| `UnityEngine.LightingSettings.FilterMode` | 3 из 3 | Advanced, Auto, None |
| `UnityEngine.TextureWrapMode` | 1 из 4 | MirrorOnce |

### Типов нет

- `UnityEngine`: AnisotropicFiltering(3), BillboardAsset(13), BillboardRenderer(1), BlendShapeBufferRange(2), BoneWeight(8), BoneWeight1(2), BoundingSphere(2), CameraClearFlags(4), CameraType(5), ColorGamut(7), ColorGamutUtility(3), ColorPrimaries(3), ColorSpace(3), ColorUsageAttribute(6), ColorUtility(3), CombineInstance(5), ComputeBufferMode(5), ComputeBufferType(7), Cubemap(20), CubemapArray(10), CubemapFace(7), CullingGroup(12), CullingGroupEvent(7), CustomRenderTexture(20), CustomRenderTextureInitializationSource(2), CustomRenderTextureManager(1), CustomRenderTextureUpdateMode(3), CustomRenderTextureUpdateZone(5), CustomRenderTextureUpdateZoneSpace(2), DepthTextureMode(4), DynamicGI(9), Flare, FlareLayer, FogMode(3), FrameDebugger(1), FrameTiming(12), FrameTimingManager(6), FrustumPlanes(6), FullScreenMode(4), FullScreenMovieControlMode(4), FullScreenMovieScalingMode(4), GL(35), GeometryUtility(4), GradientUsageAttribute(2), Graphics(41), GraphicsBuffer(15), GraphicsBufferHandle(3), GraphicsJobsFilterMode(4), HDRDisplayBitDepth(2), HDRDisplaySupportFlags(4), HDROutputSettings(15), LOD(3), LODFadeMode(3), LODGroup(12), LensFlare(4), LightBakingOutput(5), LightProbeGroup(2), LightProbeProxyVolume(15), LightProbes(14), LightProbesQuery(4), LightRenderMode(3), LightShadowCasterMode(3), LightShadows(3), LightShape(3), LightingSettings(58), LightmapBakeType(3), LightmapCompression(4), LightmapData(3), LightmapSettings(3), LightmapsMode(3), LightmapsModeLegacy(3), LineAlignment(3), LineRenderer(29), LineTextureMode(5), LineUtility(1), MaterialGlobalIlluminationFlags(5), MaterialPropertyType(7), MeshFilter(2), MeshLodRange(2), MeshTopology(5), MipmapLimitDescriptor(2), MixedLightingMode(3), MotionVectorGenerationMode(3), NPOTSupport(3), OcclusionArea(2), OcclusionPortal(1), PatchExtents(2), ProceduralCacheSize(5), ProceduralLoadingBehavior(6), ProceduralMaterial(37), ProceduralOutputType(12), ProceduralProcessorUsage(4), ProceduralPropertyDescription(10), ProceduralPropertyType(10), ProceduralTexture(4), Projector(8), ReceiveGI(2), ReflectionProbe(31), RefreshRate(5), RenderBuffer(1), RenderMode(3), RenderParams(21), RenderSettings(24), RenderTargetSetup(9), RenderTexture(38), RenderTextureCreationFlags(12), RenderTextureDescriptor(23), RenderTextureFormat(28), RenderTextureMemoryless(4), RenderTextureReadWrite(3), Renderer(49), RendererExtensions(1), RenderingLayerMask(11), RenderingPath(4), Resolution(6), ScalableBufferManager(3), ShaderVariantCollection(10), ShadowObjectsFilter(3), ShadowProjection(2), ShadowQuality(3), ShadowResolution(4), ShadowmaskMode(2), SkinWeights(5), SkinnedMeshRenderer(14), Skybox(1), SparseTexture(6), SpeedTreeWindAsset(1), StaticBatchingUtility(1), StereoTargetEyeMask(4), Texture(36), Texture2DArray(14), Texture3D(15), TextureFormat(76), TextureMipmapLimitBiasMode(2), TextureMipmapLimitGroups(4), TextureMipmapLimitSettings(2), TrailRenderer(31), TransferFunction(5), TransparencySortMode(4), WhitePoint(1)
- `UnityEngine.Camera`: CameraCallback, FieldOfViewAxis(2), GateFitMode(5), GateFitParameters(2), MonoOrStereoscopicEye(3), StereoscopicEye(2)
- `UnityEngine.CullingGroup`: StateChanged
- `UnityEngine.Experimental.GlobalIllumination`: AngularFalloffType(2), Cookie(5), DirectionalLight(10), DiscLight(12), FalloffType(5), LightDataGI(21), LightMode(4), LightmapperUtils(3), Lightmapping(3), LinearColor(6), PointLight(12), RectangleLight(13), RenderSettings(1), SpotLight(15), SpotLightBoxShape(12), SpotLightPyramidShape(14)
- `UnityEngine.Experimental.GlobalIllumination.Lightmapping`: RequestLightsDelegate
- `UnityEngine.Experimental.Rendering`: DefaultFormat(5), ExternalGPUProfiler(3), FormatUsage(14), GraphicsFormat(146), GraphicsFormatUsage(15), GraphicsFormatUtility(54), IScriptableRuntimeReflectionSystem(1), RayTracingMode(5), ScriptableRuntimeReflectionSystem(1), ScriptableRuntimeReflectionSystemSettings(1), ShaderWarmup(2), ShaderWarmupSetup(1)
- `UnityEngine.GraphicsBuffer`: IndirectDrawArgs(5), IndirectDrawIndexedArgs(6), Target(10), UsageFlags(2)
- `UnityEngine.LightProbeProxyVolume`: BoundingBoxMode(3), DataFormat(2), ProbePositionMode(2), QualityMode(2), RefreshMode(3), ResolutionMode(2)
- `UnityEngine.LightingSettings`: DenoiserType(4), FilterType(3), LightmapPackingMethod(2), LightmapPackingMode(2), Lightmapper(4)
- `UnityEngine.Mesh`: LodSelectionCurve(3), MeshData(26), MeshDataArray(3)
- `UnityEngine.ReflectionProbe`: ReflectionProbeEvent(2)
- `UnityEngine.Rendering`: AmbientMode(4), AsyncGPUReadback(7), AsyncGPUReadbackRequest(11), AttachmentDescriptor(12), AttachmentIndexArray(3), BatchBufferTarget(4), BatchCullingContext(13), BatchCullingFlags(2), BatchCullingOutput(2), BatchCullingOutputDrawCommands(16), BatchCullingProjectionType(3), BatchCullingViewType(6), BatchDrawCommand(11), BatchDrawCommandFlags(9), BatchDrawCommandIndirect(14), BatchDrawCommandProcedural(13), BatchDrawCommandProceduralIndirect(14), BatchDrawCommandType(4), BatchDrawRange(4), BatchFilterSettings(10), BatchID, BatchMaterialID, BatchMeshID, BatchPackedCullingViewID(5), BatchRendererGroup(19), BatchRendererGroupCreateInfo(3), BlendMode(11), BlendOp(36), BlendShapeBufferLayout(2), BlendState(11), BuiltinRenderTextureType(18), BuiltinShaderDefine(37), BuiltinShaderMode(3), BuiltinShaderType(7), CameraEvent(25), CameraHDRMode(2), CameraLateLatchMatrixType(4), CameraProperties(4), ColorWriteMask(5), CommandBuffer(121), CommandBufferExecutionFlags(2), CommandBufferExtensions(2), CompareFunction(9), ComputeQueueType(3), CopyTextureSupport(6), CullMode(3), CullingOptions(9), CullingResults(15), CullingSplit(7), CullingSplitMask(4), CustomMarkerCallbackFlags(2), DefaultReflectionMode(2), DepthState(3), DistanceMetric(3), DrawingSettings(15), FastMemoryFlags(3), FilteringSettings(8), FormatSwizzle(6), FoveatedRenderingCaps(4), FoveatedRenderingMode(2), GPUFence(1), GizmoSubset(2), GlobalKeyword(2), GraphicsApiValidation(9), GraphicsDeviceType(17), GraphicsFence(1), GraphicsFenceType(2), GraphicsSettings(37), GraphicsStateCollection(34), GraphicsTexture(3), GraphicsTextureDescriptor(9), GraphicsTextureDescriptorFlags(3), GraphicsTextureState(5), GraphicsTier(3), IRenderPipelineGraphicsSettings(3), IndexFormat(2), InvalidImportException, LODParameters(5), LightEvent(6), LightProbeOutsideHullStrategy(2), LightProbeUsage(4), LightShadowCasterCullingInfo(3), LightShadowResolution(5), LightUnit(5), LoadStoreActionDebugModeSettings(1), LocalKeyword(5), LocalKeywordSpace(4), MachineLearningContext(1), MachineLearningDataType(12), MachineLearningOperator(1), MachineLearningOperatorDispatcher(4), MachineLearningOperatorFactory(4), MachineLearningOperatorType(15), MachineLearningTensorDescriptor(3), MachineLearningTensorShape(9), MeshUpdateFlags(6), MetadataValue(2), ObjectIdRequest(5), ObjectIdResult(2), OnDemandRendering(3), OpaqueSortMode(3), OpenGLESVersion(6), PIX(3), PassIdentifier(2), PassType(13), PerObjectData(12), PlatformKeywordSet(3), RTClearFlags(16), RasterState(6), RayTracingAABBsInstanceConfig(11), RayTracingAccelerationStructure(20), RayTracingAccelerationStructureBuildFlags(4), RayTracingGeometryInstanceConfig(22), RayTracingInstanceCullingConfig(12), RayTracingInstanceCullingFlags(8), RayTracingInstanceCullingMaterialTest(3), RayTracingInstanceCullingResults(2), RayTracingInstanceCullingShaderTagConfig(2), RayTracingInstanceCullingTest(7), RayTracingInstanceMaterialCRC(2), RayTracingInstanceMaterialConfig(4), RayTracingInstanceTriangleCullingConfig(4), RayTracingMeshInstanceConfig(18), RayTracingMultiGeometryInstanceConfig(16), RayTracingShader(25), RayTracingSubGeometryDesc(6), RayTracingSubMeshFlags(4), RayTracingSubMeshFlagsConfig(3), RealtimeGICPUUsage(4), RecreatePipelineOnChangeAttribute, ReflectionCubemapCompression(3), ReflectionProbeBlendInfo(2), ReflectionProbeClearFlags(2), ReflectionProbeMode(3), ReflectionProbeRefreshMode(3), ReflectionProbeSortingCriteria(5), ReflectionProbeTimeSlicingMode(3), ReflectionProbeUsage(4), RenderBufferLoadAction(3), RenderBufferStoreAction(4), RenderPipeline(13), RenderPipelineAsset(28), RenderPipelineGlobalSettings(8), RenderPipelineGraphicsSettingsCollection(1), RenderPipelineGraphicsSettingsExtensions(2), RenderPipelineManager(2), RenderQueue(6), RenderQueueRange(7), RenderStateBlock(6), RenderStateMask(6), RenderTargetBinding(7), RenderTargetBlendState(8), RenderTargetFlags(4), RenderTargetIdentifier(2), RenderTextureSubElement(5), RendererList(2), RendererListParams(8), RendererListStatus(4), RenderingThreadingMode(7), ResourceFormattedPathsAttribute, ResourcePathAttribute, ResourcePathsAttribute, ResourcePathsBaseAttribute(3), ScopedRenderPass(1), ScopedSubPass(1), ScriptableCullingParameters(30), ScriptableRenderContext(36), SearchType(4), ShaderConstantType(3), ShaderKeyword(8), ShaderKeywordSet(4), ShaderKeywordType(6), ShaderParamType(6), ShaderPropertyFlags(12), ShaderPropertyType(6), ShaderTagId(4), ShadingRateCombiner(4), ShadingRateCombinerStage(2), ShadingRateFragmentSize(9), ShadingRateImage(3), ShadingRateInfo(6), ShadowCastersCullingInfos(2), ShadowCastingMode(4), ShadowDrawingSettings(8), ShadowMapPass(15), ShadowSamplingMode(3), ShadowSplitData(8), SinglePassStereoMode(4), SortingCriteria(10), SortingGroup(5), SortingLayerRange(3), SortingSettings(5), SphericalHarmonicsL2(5), SplashScreen(4), StencilOp(8), StencilState(16), SubMeshDescriptor(7), SubPassDescriptor(3), SubPassFlags(7), SupportedOnRenderPipelineAttribute(4), SupportedRenderingFeatures(36), SynchronisationStage(2), SynchronisationStageFlags(4), TextureDimension(8), ThreadedBatchContext(4), UISubset(3), UVChannelFlags(4), VertexAttribute(14), VertexAttributeDescriptor(4), VertexAttributeFormat(12), VideoShadersIncludeMode(3), VisibleLight(13), VisibleReflectionProbe(9), Watermark(2)
- `UnityEngine.Rendering.BatchRendererGroup`: OnFinishedCulling, OnPerformCulling
- `UnityEngine.Rendering.GraphicsStateCollection`: GraphicsState(24), ShaderVariant(3)
- `UnityEngine.Rendering.MachineLearningOperatorFactory`: ConvDescriptor(9), GemmDescriptor(9), IdentityDescriptor(2), ReduceDescriptor(4)
- `UnityEngine.Rendering.RayTracingAccelerationStructure`: BuildSettings(2), ManagementMode(2), RASSettings(3), RayTracingModeMask(6), Settings(6)
- `UnityEngine.Rendering.RenderPipeline`: StandardRequest(5)
- `UnityEngine.Rendering.RendererUtils`: RendererListDesc(14)
- `UnityEngine.Rendering.SplashScreen`: StopBehavior(2)
- `UnityEngine.Rendering.SupportedOnRenderPipelineAttribute`: SupportedMode(3)
- `UnityEngine.Rendering.SupportedRenderingFeatures`: LightmapMixedBakeModes(4), ReflectionProbeModes(2)
- `UnityEngine.Rendering.VirtualTexturing`: GPUCacheSetting(2), Procedural, Resolver(5), Streaming(7), System(2)
- `UnityEngine.ShaderVariantCollection`: ShaderVariant(3)
- `UnityEngine.Shaders`: ShaderStage(10), ShaderStageFlags(12), Utility(2), VariantsUploadedToGpuLastFrame(3)
- `UnityEngine.Shaders.VariantsUploadedToGpuLastFrame`: UploadData(5)
- `UnityEngine.Texture2D`: EXRFlags(5)

## FR-API-06 — Физика 3D

Типов: 20 из 79; членов: 87 из 750.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `UnityEngine.Rigidbody` | 42 из 50 | AddExplosionForce, AddForceAtPosition, AddRelativeForce, AddRelativeTorque, ClosestPointOnBounds, GetAccumulatedForce, GetAccumulatedTorque, GetPointVelocity, GetRelativePointVelocity, IsSleeping, Move, MovePosition, MoveRotation, PublishTransform, ResetCenterOfMass, ResetInertiaTensor, Sleep, SweepTest, SweepTestAll, WakeUp, angularDamping, automaticCenterOfMass, automaticInertiaTensor, centerOfMass, collisionDetectionMode, detectCollisions, excludeLayers, includeLayers, inertiaTensor, inertiaTensorRotation, interpolation, linearDamping, linearVelocity, maxAngularVelocity, maxDepenetrationVelocity, maxLinearVelocity, position, rotation, sleepThreshold, solverIterations, solverVelocityIterations, worldCenterOfMass |
| `UnityEngine.Physics` | 35 из 54 | AllLayers, BakeMesh, BoxCastNonAlloc, CapsuleCastNonAlloc, ClosestPoint, ComputePenetration, GetIgnoreCollision, GetIgnoreLayerCollision, IgnoreCollision, IgnoreLayerCollision, IgnoreRaycastLayer, OverlapBoxNonAlloc, OverlapCapsuleNonAlloc, RebuildBroadphaseRegions, Simulate, SphereCastNonAlloc, SyncTransforms, bounceThreshold, clothGravity, defaultContactOffset, defaultMaxAngularSpeed, defaultMaxDepenetrationVelocity, defaultPhysicsScene, defaultSolverIterations, defaultSolverVelocityIterations, generateOnTriggerStayEvents, improvedPatchFriction, interCollisionDistance, interCollisionStiffness, invokeCollisionCallbacks, queriesHitBackfaces, queriesHitTriggers, reuseCollisionCallbacks, simulationMode, sleepThreshold |
| `UnityEngine.Collider` | 17 из 18 | ClosestPoint, ClosestPointOnBounds, GeometryHolder, GetGeometry, Raycast, attachedArticulationBody, attachedRigidbody, bounds, contactOffset, enabled, excludeLayers, hasModifiableContacts, includeLayers, layerOverridePriority, material, providesContacts, sharedMaterial |
| `UnityEngine.Collision` | 16 из 22 | GetContact, GetContacts, angularVelocity, articulationBody, body, contactCount, impulse, linearVelocity, thisAngularVelocity, thisArticulationBody, thisBody, thisCollider, thisGameObject, thisLinearVelocity, thisRigidbody, thisTransform |
| `UnityEngine.Joint` | 12 из 14 | anchor, autoConfigureConnectedAnchor, axis, breakForce, breakTorque, connectedAnchor, connectedArticulationBody, connectedMassScale, currentForce, currentTorque, enablePreprocessing, massScale |
| `UnityEngine.HingeJoint` | 9 из 10 | angle, extendedLimits, limits, motor, spring, useAcceleration, useMotor, useSpring, velocity |
| `UnityEngine.RaycastHit` | 9 из 14 | articulationBody, barycentricCoordinate, colliderEntityId, colliderInstanceID, lightmapCoord, rigidbody, textureCoord, textureCoord2, triangleIndex |
| `UnityEngine.CharacterController` | 5 из 14 | center, collisionFlags, detectCollisions, enableOverlapRecovery, minMoveDistance |
| `UnityEngine.ContactPoint` | 4 из 6 | impulse, otherCollider, separation, thisCollider |
| `UnityEngine.RaycastCommand` | 3 из 7 | ScheduleBatch, physicsScene, queryParameters |
| `UnityEngine.SpringJoint` | 3 из 5 | damper, spring, tolerance |
| `UnityEngine.CapsuleCollider` | 2 из 4 | center, direction |
| `UnityEngine.Ray` | 1 из 4 | ToString |
| `UnityEngine.MeshCollider` | 1 из 3 | cookingOptions |
| `UnityEngine.SphereCollider` | 1 из 2 | center |

### Типов нет

- `UnityEngine`: ArticulationBody(90), ArticulationDofLock(3), ArticulationDrive(8), ArticulationDriveAxis(3), ArticulationDriveType(4), ArticulationJacobian(4), ArticulationJointType(4), ArticulationReducedSpace(2), BoxcastCommand(9), CapsulecastCommand(9), CharacterJoint(10), ClosestPointCommand(7), Cloth(32), ClothSkinningCoefficient(2), ClothSphereColliderPair(2), ColliderHit(3), CollisionDetectionMode(4), ConfigurableJoint(31), ConfigurableJointMotion(3), ConstantForce(4), ContactPair(23), ContactPairHeader(17), ContactPairPoint(8), ControllerColliderHit(9), JointDrive(4), JointLimits(5), JointMotor(3), JointProjectionMode(3), JointSpring(3), MeshColliderCookingOptions(6), ModifiableContactPair(36), ModifiableMassProperties(4), OverlapBoxCommand(6), OverlapCapsuleCommand(6), OverlapSphereCommand(5), PhysicsMaterial(5), PhysicsMaterialCombine(4), PhysicsScene(14), PhysicsSceneExtensions(1), QueryParameters(5), QueryTriggerInteraction(3), RigidbodyInterpolation(3), RotationDriveMode(2), SimulationMode(3), SimulationOption(4), SimulationStage(5), SoftJointLimit(3), SoftJointLimitSpring(2), SpherecastCommand(8), TerrainCollider(1), WheelCollider(21), WheelFrictionCurve(5), WheelHit(8), WindZone(6), WindZoneMode(2)
- `UnityEngine.Collider2D`: CompositeOperation(5)
- `UnityEngine.Physics`: ContactEventDelegate
- `UnityEngine.Rigidbody2D`: SlideMovement(16), SlideResults(5)

## FR-API-07 — Физика 2D

Типов: 32 из 233; членов: 103 из 2288.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `UnityEngine.Physics2D` | 59 из 74 | BoxCastAll, CapsuleCast, CapsuleCastAll, CircleCastAll, ClosestPoint, Distance, GetContactColliders, GetContacts, GetIgnoreCollision, GetIgnoreLayerCollision, GetLayerCollisionMask, GetRayIntersection, GetRayIntersectionAll, IgnoreCollision, IgnoreLayerCollision, IgnoreRaycastLayer, IsTouching, IsTouchingLayers, LinecastAll, MaxPolygonShapeVertices, OverlapArea, OverlapAreaAll, OverlapCapsule, OverlapCapsuleAll, OverlapCollider, SetLayerCollisionMask, Simulate, SyncTransforms, angularSleepTolerance, autoSimulation, baumgarteScale, baumgarteTOIScale, bounceThreshold, callbacksOnDisable, changeStopsCallbacks, contactThreshold, defaultContactOffset, defaultPhysicsScene, deleteStopsCallbacks, jobOptions, linearSleepTolerance, maxAngularCorrection, maxLinearCorrection, maxRotationSpeed, maxSubStepCount, maxTranslationSpeed, minPenetrationForPenalty, minSubStepFPS, positionIterations, queriesStartInColliders, raycastsHitTriggers, raycastsStartInColliders, reuseCollisionCallbacks, simulationLayers, simulationMode, timeToSleep, useSubStepContacts, useSubStepping, velocityIterations |
| `UnityEngine.Rigidbody2D` | 46 из 63 | AddForceX, AddForceY, AddRelativeForce, AddRelativeForceX, AddRelativeForceY, Cast, ClosestPoint, Distance, GetAttachedColliders, GetContactColliders, GetContacts, GetPoint, GetPointVelocity, GetRelativePoint, GetRelativePointVelocity, GetRelativeVector, GetShapes, GetVector, IsSleeping, IsTouching, IsTouchingLayers, MovePositionAndRotation, Overlap, OverlapPoint, SetRotation, Slide, angularDamping, attachedColliderCount, centerOfMass, constraints, excludeLayers, includeLayers, inertia, interpolation, linearDamping, linearVelocity, linearVelocityX, linearVelocityY, localToWorldMatrix, sharedMaterial, sleepMode, totalForce, totalTorque, useAutoMass, useFullKinematicContacts, worldCenterOfMass |
| `UnityEngine.Texture2D` | 38 из 44 | ClearMinimumMipmapLevel, ClearRequestedMipmapLevel, Compress, CopyPixels, CreateExternalTexture, GenerateAtlas, GetPixelBilinear, GetPixelData, GetPixels, GetRawTextureData, IsRequestedMipmapLevelLoaded, LoadRawTextureData, PackTextures, ReadPixels, Reinitialize, Resize, SetPixelData, UpdateExternalTexture, activeMipmapLimit, alphaIsTransparency, blackTexture, calculatedMipmapLevel, desiredMipmapLevel, format, grayTexture, ignoreMipmapLimit, linearGrayTexture, loadedMipmapLevel, loadingMipmapLevel, minimumMipmapLevel, mipmapLimitGroup, normalTexture, redTexture, requestedMipmapLevel, streamingMipmaps, streamingMipmapsPriority, vtOnly, whiteTexture |
| `UnityEngine.Collider2D` | 35 из 41 | CanContact, Cast, ClosestPoint, CreateMesh, Distance, GetContactColliders, GetContacts, GetShapeBounds, GetShapeHash, GetShapes, IsTouching, IsTouchingLayers, Overlap, OverlapPoint, Raycast, bounceCombine, bounds, callbackLayers, composite, compositeCapable, compositeOperation, compositeOrder, contactCaptureLayers, contactMask, density, errorState, excludeLayers, forceReceiveLayers, forceSendLayers, frictionCombine, includeLayers, layerOverridePriority, localToWorldMatrix, shapeCount, sharedMaterial |
| `UnityEngine.CompositeCollider2D` | 12 из 12 | GenerateGeometry, GetCompositedColliders, GetPath, GetPathPointCount, edgeRadius, generationType, geometryType, offsetDistance, pathCount, pointCount, useDelaunayMesh, vertexDistance |
| `UnityEngine.ContactPoint2D` | 11 из 13 | bounciness, collider, enabled, friction, normalImpulse, otherCollider, otherRigidbody, relativeVelocity, rigidbody, separation, tangentImpulse |
| `UnityEngine.EdgeCollider2D` | 10 из 11 | GetPoints, Reset, SetPoints, adjacentEndPoint, adjacentStartPoint, edgeCount, pointCount, points, useAdjacentEndPoint, useAdjacentStartPoint |
| `UnityEngine.Joint2D` | 9 из 11 | GetReactionForce, GetReactionTorque, attachedRigidbody, breakAction, breakForce, breakTorque, collideConnected, reactionForce, reactionTorque |
| `UnityEngine.PlatformEffector2D` | 9 из 11 | oneWay, rotationalOffset, sideAngleVariance, sideArc, sideBounce, sideFriction, useOneWayGrouping, useSideBounce, useSideFriction |
| `UnityEngine.PolygonCollider2D` | 9 из 9 | CreateFromSprite, CreatePrimitive, GetPath, GetTotalPointCount, SetPath, autoTiling, pathCount, points, useDelaunayMesh |
| `UnityEngine.SliderJoint2D` | 8 из 11 | GetMotorForce, autoConfigureAngle, jointSpeed, jointTranslation, limitState, limits, motor, referenceAngle |
| `UnityEngine.PointEffector2D` | 7 из 8 | angularDamping, distanceScale, forceMode, forceSource, forceTarget, forceVariation, linearDamping |
| `UnityEngine.WheelJoint2D` | 7 из 8 | GetMotorTorque, jointAngle, jointLinearSpeed, jointSpeed, jointTranslation, motor, suspension |
| `UnityEngine.HingeJoint2D` | 6 из 10 | GetMotorTorque, jointAngle, jointSpeed, limitState, referenceAngle, useConnectedAnchor |
| `UnityEngine.AreaEffector2D` | 5 из 7 | angularDamping, forceTarget, forceVariation, linearDamping, useGlobalAngle |
| `UnityEngine.BuoyancyEffector2D` | 5 из 7 | angularDamping, flowAngle, flowMagnitude, flowVariation, linearDamping |
| `UnityEngine.SurfaceEffector2D` | 5 из 6 | forceScale, speedVariation, useBounce, useContactForce, useFriction |
| `UnityEngine.Tilemaps.TilemapCollider2D` | 5 из 5 | ProcessTilemapChanges, extrusionFactor, hasTilemapChanges, maximumTileChangeCount, useDelaunayMesh |
| `UnityEngine.Collision2D` | 4 из 12 | GetContacts, enabled, otherCollider, otherRigidbody |
| `UnityEngine.FixedJoint2D` | 3 из 3 | dampingRatio, frequency, referenceAngle |
| `UnityEngine.BoxCollider2D` | 2 из 4 | autoTiling, center |
| `UnityEngine.CircleCollider2D` | 1 из 2 | center |
| `UnityEngine.CollisionDetectionMode2D` | 1 из 3 | None |
| `UnityEngine.DistanceJoint2D` | 1 из 3 | autoConfigureDistance |
| `UnityEngine.RaycastHit2D` | 1 из 8 | centroid |
| `UnityEngine.SpringJoint2D` | 1 из 4 | autoConfigureDistance |

### Типов нет

- `Unity.U2D.Physics`: CapsuleGeometry(18), ChainGeometry(6), ChainSegmentGeometry(13), CircleGeometry(16), PhysicsAABB(14), PhysicsBody(82), PhysicsBodyDefinition(20), PhysicsCallbacks, PhysicsChain(26), PhysicsChainDefinition(5), PhysicsComposer(21), PhysicsConstants(3), PhysicsCoreSettings2D(21), PhysicsDestructor(2), PhysicsDistanceJoint(46), PhysicsDistanceJointDefinition(24), PhysicsEvents, PhysicsFixedJoint(36), PhysicsFixedJointDefinition(16), PhysicsHandle(9), PhysicsHingeJoint(45), PhysicsHingeJointDefinition(23), PhysicsIgnoreJoint(32), PhysicsIgnoreJointDefinition(4), PhysicsJoint(31), PhysicsLayers(4), PhysicsMask(12), PhysicsMath(27), PhysicsPlane(5), PhysicsQuery(17), PhysicsRelativeJoint(42), PhysicsRelativeJointDefinition(22), PhysicsRotate(27), PhysicsShape(65), PhysicsShapeDefinition(14), PhysicsSliderJoint(45), PhysicsSliderJointDefinition(22), PhysicsSpace(22), PhysicsTransform(9), PhysicsUserData(7), PhysicsWheelJoint(42), PhysicsWheelJointDefinition(21), PhysicsWorld(158), PhysicsWorldDefinition(38), PolygonGeometry(25), SegmentGeometry(17)
- `Unity.U2D.Physics.PhysicsBody`: BatchForce(4), BatchImpulse(4), BatchTransform(4), BatchVelocity(3), BodyConstraints(6), BodyType(3), BuoyancyInput(9), MassConfiguration(3), TransformWriteMode(4), TransformWriteTween(12), WindInput(6)
- `Unity.U2D.Physics.PhysicsCallbacks`: BodyUpdateCallbackTargets(2), ContactCallbackTargets(3), IBodyUpdateCallback(1), IContactCallback(2), IContactFilterCallback(1), IJointThresholdCallback(1), IPreSolveCallback(1), ITransformChangedCallback(1), ITransformWriteCallback(2), ITriggerCallback(2), JointThresholdCallbackTargets(2), TriggerCallbackTargets(3)
- `Unity.U2D.Physics.PhysicsCallbacks.BodyUpdateCallbackTargets`: BodyUpdateTarget(2)
- `Unity.U2D.Physics.PhysicsCallbacks.ContactCallbackTargets`: ContactBeginTarget(3), ContactEndTarget(3)
- `Unity.U2D.Physics.PhysicsCallbacks.JointThresholdCallbackTargets`: JointThresholdTarget(2)
- `Unity.U2D.Physics.PhysicsCallbacks.TriggerCallbackTargets`: TriggerBeginTarget(3), TriggerEndTarget(3)
- `Unity.U2D.Physics.PhysicsComposer`: LayerHandle, Operation(4)
- `Unity.U2D.Physics.PhysicsDestructor`: FragmentGeometry, FragmentResult(5), SliceResult(4)
- `Unity.U2D.Physics.PhysicsEvents`: BodyUpdateEvent(3), ContactBeginEvent(3), ContactEndEvent(3), ContactFilterEvent(3), ContactHitEvent(6), JointThresholdEvent(1), PostSimulateEventHandler, PreSimulateEventHandler, PreSolveEvent(5), TransformChangeEvent(2), TransformTweenWriteEvent(6), TransformWriteEvent(6), TriggerBeginEvent(2), TriggerEndEvent(2), WorldDefinitionChangeEventHandler, WorldDrawResultsEventHandler
- `Unity.U2D.Physics.PhysicsJoint`: JointType(7)
- `Unity.U2D.Physics.PhysicsMask`: ResetBitIterator, SetBitIterator, ShowAsPhysicsMaskAttribute
- `Unity.U2D.Physics.PhysicsQuery`: CastRayInput(4), CastResult(5), CastShapeInput(5), CastShapePairInput(7), DistanceInput(5), DistanceResult(5), QueryFilter(8), SegmentDistanceResult(5), ShapeSweep(5), TimeOfImpactInput(5), TimeOfImpactResult(4), WorldCastMode(3), WorldCastResult(5), WorldMoverInput(10), WorldMoverResult(4), WorldOverlapResult(2)
- `Unity.U2D.Physics.PhysicsQuery.CastResult`: SortAscendingOrder
- `Unity.U2D.Physics.PhysicsQuery.DistanceResult`: SortAscendingOrder
- `Unity.U2D.Physics.PhysicsQuery.SegmentDistanceResult`: SortAscendingOrder
- `Unity.U2D.Physics.PhysicsQuery.TimeOfImpactResult`: SortAscendingOrder, State(5)
- `Unity.U2D.Physics.PhysicsQuery.WorldCastResult`: SortAscendingOrder
- `Unity.U2D.Physics.PhysicsShape`: Contact(4), ContactFilter(8), ContactFilterGroupMode(2), ContactFilterMode(2), ContactId(2), ContactManifold(6), MoverCollision(3), MoverData(2), ShapeArray(10), ShapeProxy(11), ShapeType(5), SurfaceMaterial(10)
- `Unity.U2D.Physics.PhysicsShape.ContactManifold`: ManifoldPoint(11), ManifoldPointArray(4)
- `Unity.U2D.Physics.PhysicsShape.SurfaceMaterial`: MixingMode(5)
- `Unity.U2D.Physics.PhysicsSpace`: CastResult(2), ProxyHandle(2), ProxyResult(2), ShapeSpace(4)
- `Unity.U2D.Physics.PhysicsSpace.CastResult`: SortAscendingOrder
- `Unity.U2D.Physics.PhysicsWorld`: DrawColors(21), DrawContactType(4), DrawFillOptions(4), DrawOptions(18), DrawResults(11), DrawTarget(3), ExplosionDefinition(7), IgnoreFilter(11), RenderingMode(3), SimulationType(3), Snapshot(3), TransformChangeMode(4), TransformChangeReason(11), TransformPlane(4), TransformPlaneCustom(7), TransformTweenMode(4), TransformWriteMode(4), WorldCapacity(6), WorldCounters(14), WorldProfile(26)
- `Unity.U2D.Physics.PhysicsWorld.DrawResults`: CapsuleGeometryElement(7), CircleGeometryElement(6), LineElement(5), PointElement(5), PolygonGeometryElement(15)
- `Unity.U2D.Physics.PolygonGeometry`: ConvexHull(4)
- `UnityEngine`: AnchoredJoint2D(3), ColliderArray2D(4), ColliderDistance2D(6), ColliderErrorState2D(3), ConstantForce2D(3), ContactFilter2D(24), CustomCollider2D(6), Effector2D(2), EffectorForceMode2D(3), EffectorSelection2D(2), FrictionJoint2D(2), JointBreakAction2D(4), JointLimitState2D(4), JointSuspension2D(3), JointTranslationLimits2D(2), PhysicsJobOptions2D(17), PhysicsMaterial2D(5), PhysicsMaterialCombine2D(5), PhysicsScene2D(17), PhysicsSceneExtensions2D(1), PhysicsShape2D(8), PhysicsShapeGroup2D(18), PhysicsShapeType2D(4), PhysicsUpdateBehaviour2D, Ray2D(4), RelativeJoint2D(7), RigidbodyConstraints2D(6), RigidbodyInterpolation2D(3), RigidbodySleepMode2D(3), SimulationMode2D(3), TargetJoint2D(6)
- `UnityEngine.CompositeCollider2D`: GenerationType(2), GeometryType(2)

## FR-API-08 — Анимация, Playables, Timeline

Типов: 19 из 113; членов: 91 из 1004.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `UnityEngine.Animator` | 99 из 112 | ApplyBuiltinRootMotion, CrossFade, CrossFadeInFixedTime, GetAnimatorTransitionInfo, GetBehaviour, GetBehaviours, GetBoneTransform, GetCurrentAnimationClipState, GetCurrentAnimatorClipInfo, GetCurrentAnimatorClipInfoCount, GetCurrentAnimatorStateInfo, GetIKHintPosition, GetIKHintPositionWeight, GetIKPosition, GetIKPositionWeight, GetIKRotation, GetIKRotationWeight, GetLayerIndex, GetLayerName, GetNextAnimationClipState, GetNextAnimatorClipInfo, GetNextAnimatorClipInfoCount, GetNextAnimatorStateInfo, GetParameter, GetQuaternion, GetVector, HasState, InterruptMatchTarget, IsControlled, IsInTransition, IsParameterControlledByCurve, MatchTarget, PlayInFixedTime, Rebind, ResetControllerState, SetBoneLocalRotation, SetIKHintPosition, SetIKHintPositionWeight, SetIKPosition, SetIKPositionWeight, SetIKRotation, SetIKRotationWeight, SetLookAtPosition, SetLookAtWeight, SetQuaternion, SetTarget, SetVector, StartPlayback, StartRecording, StopPlayback, StopRecording, StringToHash, Update, WriteDefaultValues, angularVelocity, animatePhysics, applyRootMotion, avatar, avatarRoot, bodyPosition, … (+39) |
| `UnityEngine.AnimationClip` | 16 из 17 | AddEvent, ClearCurves, EnsureQuaternionContinuity, SampleAnimation, SetCurve, empty, events, frameRate, hasGenericRootTransform, hasMotionCurves, hasMotionFloatCurves, hasRootCurves, humanMotion, legacy, localBounds, wrapMode |
| `UnityEngine.Playables.PlayableGraph` | 9 из 25 | DestroyOutput, DestroyPlayable, DestroySubgraph, GetEditorName, GetOutputByType, GetOutputCountByType, GetResolver, GetRootPlayableCount, SetResolver |
| `UnityEngine.AnimationEvent` | 7 из 12 | animationState, animatorClipInfo, animatorStateInfo, isFiredByAnimator, isFiredByLegacy, messageOptions, objectReferenceParameter |
| `UnityEngine.Playables.PlayableDirector` | 7 из 23 | ClearGenericBinding, ClearReferenceValue, DeferredEvaluate, GetReferenceValue, RebindPlayableGraphOutputs, SetReferenceValue, initialTime |
| `UnityEngine.Playables.FrameData` | 6 из 13 | effectiveParentDelay, effectiveParentSpeed, evaluationType, output, timeHeld, timeLooped |
| `UnityEngine.Playables.AnimationPlayableUtilities` | 3 из 5 | Play, PlayAnimatorController, PlayLayerMixer |
| `UnityEngine.Animations.AnimationClipPlayable` | 2 из 6 | GetApplyPlayableIK, SetApplyPlayableIK |
| `UnityEngine.Animations.AnimationLayerMixerPlayable` | 2 из 5 | Null, SetLayerMaskFromAvatarMask |
| `UnityEngine.Playables.PlayableBehaviour` | 2 из 10 | OnBehaviourDelay, PrepareData |
| `UnityEngine.Animations.AnimationMixerPlayable` | 1 из 2 | Null |
| `UnityEngine.Playables.DirectorUpdateMode` | 1 из 4 | DSPClock |
| `UnityEngine.Playables.PlayableAsset` | 1 из 3 | outputs |
| `UnityEngine.Playables.PlayableOutput` | 1 из 1 | Null |
| `UnityEngine.Playables.PlayState` | 1 из 3 | Delayed |
| `UnityEngine.Playables.ScriptPlayableOutput` | 1 из 2 | Null |

### Типов нет

- `UnityEngine`: Animation(22), AnimationBlendMode(2), AnimationClipPair(2), AnimationCullingType(2), AnimationCurve(18), AnimationEventInfo(11), AnimationInfo(2), AnimationState(13), AnimationUpdateMode(2), AnimatorClipInfo(2), AnimatorControllerParameter(6), AnimatorControllerParameterType(4), AnimatorCullingMode(3), AnimatorOverrideController(6), AnimatorRecorderMode(3), AnimatorStateInfo(11), AnimatorTransitionInfo(9), AnimatorUpdateMode(3), AnimatorUtility(2), ArmDof(10), Avatar(3), AvatarBuilder(2), AvatarIKGoal(4), AvatarIKHint(4), AvatarMask(10), AvatarMaskBodyPart(14), AvatarTarget(6), BodyDof(10), FingerDof(5), HeadDof(13), HumanBodyBones(56), HumanBone(3), HumanDescription(11), HumanLimit(5), HumanPartDof(16), HumanPose(6), HumanPoseHandler(6), HumanTrait(12), IAnimationClipSource(1), Keyframe(8), LegDof(9), MatchTargetWeightMask(2), Motion, RuntimeAnimatorController(1), SharedBetweenAnimatorsAttribute, SkeletonBone(4), SkinQuality(4), StateMachineBehaviour(7), WeightedMode(4), WrapMode(5)
- `UnityEngine.Animations`: AimConstraint(18), AnimationHumanStream(37), AnimationPlayableBinding(1), AnimationSceneHandleUtility(3), AnimationScriptPlayable(5), AnimationStream(12), AnimationStreamHandleUtility(6), AnimatorControllerPlayable(30), AnimatorJobExtensions(12), Axis(4), BoundProperty(6), ConstraintSource(2), CustomStreamPropertyType(3), DiscreteEvaluationAttribute, GenericBinding(9), GenericBindingUtility(7), IAnimationJob(2), IAnimationJobPlayable(2), IAnimationPreviewable(1), IAnimationWindowPreview(4), IConstraint(10), LookAtConstraint(15), MuscleHandle(5), NotKeyableAttribute, ParentConstraint(20), PositionConstraint(13), PropertySceneHandle(10), PropertyStreamHandle(12), RotationConstraint(13), ScaleConstraint(13), TransformSceneHandle(15), TransformStreamHandle(22)
- `UnityEngine.Animations.AimConstraint`: WorldUpType(5)
- `UnityEngine.Playables`: DataStreamType(4), INotification(1), INotificationReceiver(1), IPlayableAsset(3), Notification(1), PlayableBinding(6), PlayableExtensions(37), PlayableOutputExtensions(15), PlayableTraversalMode(2), ScriptPlayableBinding(1)
- `UnityEngine.Playables.FrameData`: EvaluationType(2)

## FR-API-09 — Аудио

Типов: 8 из 67; членов: 28 из 333.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `UnityEngine.AudioSource` | 38 из 53 | DisableGamepadOutput, GamepadSpeakerSupportsOutputType, GetAmbisonicDecoderFloat, GetCustomCurve, GetOutputData, GetSpatializerFloat, GetSpectrumData, Pause, PlayClipAtPoint, PlayDelayed, PlayOnGamepad, PlayOneShot, PlayScheduled, SetAmbisonicDecoderFloat, SetCustomCurve, SetScheduledEndTime, SetScheduledStartTime, SetSpatializerFloat, UnPause, bypassEffects, bypassListenerEffects, bypassReverbZones, gamepadSpeakerOutputType, generator, generatorInstance, ignoreListenerPause, ignoreListenerVolume, isVirtual, outputAudioMixerGroup, panStereo, resource, reverbZoneMix, spatialize, spatializePostEffects, spread, time, timeSamples, velocityUpdateMode |
| `UnityEngine.AudioReverbZone` | 15 из 17 | HFReference, LFReference, decayHFRatio, decayTime, density, diffusion, reflections, reflectionsDelay, reverb, reverbDelay, reverbPreset, room, roomHF, roomLF, roomRolloffFactor |
| `UnityEngine.Audio.AudioMixer` | 6 из 8 | ClearFloat, FindMatchingGroups, FindSnapshot, TransitionToSnapshots, outputAudioMixerGroup, updateMode |
| `UnityEngine.AudioListener` | 4 из 5 | GetOutputData, GetSpectrumData, pause, velocityUpdateMode |
| `UnityEngine.Audio.AudioPlayableOutput` | 3 из 4 | GetEvaluateOnSeek, Null, SetEvaluateOnSeek |

### Типов нет

- `UnityEngine`: AudioChorusFilter(8), AudioClip(16), AudioCompressionFormat(10), AudioConfiguration(5), AudioDataLoadState(4), AudioDistortionFilter(1), AudioEchoFilter(4), AudioExtensions(1), AudioHighPassFilter(2), AudioLowPassFilter(3), AudioRenderer(4), AudioReverbFilter(15), AudioReverbPreset(28), AudioSettings(11), AudioSourceCurveType(4), AudioSpatialExperience(3), AudioSpeakerMode(8), AudioType(13), AudioVelocityUpdateMode(3), FFTWindow(6), GamepadSpeakerOutputType(3)
- `UnityEngine.Audio`: AudioFormat(4), AudioMixerGroup(1), AudioMixerPlayable(1), AudioMixerSnapshot(1), AudioMixerUpdateMode(2), AudioPlayableBinding(1), AudioResource, ChannelBuffer(4), ControlContext(14), GeneratorInstance(2), IAudioGenerator(1), MessageExtensions(2), ProcessorInstance(2), RealtimeContext(3), RootOutputInstance(2)
- `UnityEngine.Audio.ControlContext`: Manual(5)
- `UnityEngine.Audio.GeneratorInstance`: Arguments, Configuration(5), ICapabilities(3), IRealtime(1), Properties, Result(5), Setup(2)
- `UnityEngine.Audio.IAudioGenerator`: Serializable(3)
- `UnityEngine.Audio.ProcessorInstance`: AvailableData, CreationParameters(2), IRealtime(1), Message(2), Pipe(2), Response(2), UpdateSetting(4), UpdatedDataContext
- `UnityEngine.Audio.ProcessorInstance.AvailableData`: Element(1)
- `UnityEngine.Audio.RootOutputInstance`: IRealtime(4)
- `UnityEngine.AudioClip`: PCMReaderCallback, PCMSetPositionCallback
- `UnityEngine.AudioSettings`: AudioConfigurationChangeHandler, Mobile(5)

## FR-API-10 — Частицы и VFX

Типов: 1 из 106; членов: 11 из 1026.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `UnityEngine.ParticleSystem` | 64 из 75 | AllocateAxisOfRotationAttribute, AllocateCustomDataAttribute, AllocateMeshIndexAttribute, GetCustomParticleData, GetParticles, GetPlaybackState, GetTrails, IsAlive, Pause, ResetPreMappedBufferMemory, SetCustomParticleData, SetMaximumPreMappedBufferCounts, SetParticles, SetParticlesAndTrails, SetPlaybackState, SetTrails, Simulate, TriggerSubEmitter, automaticCullingEnabled, collision, colorBySpeed, colorOverLifetime, customData, emission, enableEmission, externalForces, forceOverLifetime, has3DParticleRotations, hasNonUniformParticleSizes, inheritVelocity, isEmitting, isPaused, isStopped, lifetimeByEmitterSpeed, lights, limitVelocityOverLifetime, main, maxParticles, noise, playOnAwake, playbackSpeed, proceduralSimulationSupported, randomSeed, rotationBySpeed, rotationOverLifetime, scalingMode, shape, simulationSpace, sizeBySpeed, sizeOverLifetime, startDelay, startLifetime, startRotation, startRotation3D, startSize, startSpeed, subEmitters, textureSheetAnimation, time, totalTime, … (+4) |

### Типов нет

- `UnityEngine`: ParticleCollisionEvent(5), ParticlePhysicsExtensions(5), ParticleSystemAnimationMode(2), ParticleSystemAnimationRowMode(3), ParticleSystemAnimationTimeMode(3), ParticleSystemAnimationType(2), ParticleSystemBakeMeshOptions(3), ParticleSystemBakeTextureOptions(6), ParticleSystemColliderQueryMode(3), ParticleSystemCollisionMode(2), ParticleSystemCollisionQuality(3), ParticleSystemCollisionType(2), ParticleSystemCullingMode(4), ParticleSystemCurveMode(4), ParticleSystemCustomData(2), ParticleSystemCustomDataMode(3), ParticleSystemEmissionType(2), ParticleSystemEmitterVelocityMode(3), ParticleSystemForceField(18), ParticleSystemForceFieldShape(4), ParticleSystemGameObjectFilter(3), ParticleSystemGradientMode(5), ParticleSystemGravitySource(2), ParticleSystemInheritVelocityMode(2), ParticleSystemMeshDistribution(2), ParticleSystemMeshShapeType(3), ParticleSystemNoiseQuality(3), ParticleSystemOverlapAction(3), ParticleSystemRenderMode(6), ParticleSystemRenderSpace(5), ParticleSystemRenderer(42), ParticleSystemRingBufferMode(3), ParticleSystemScalingMode(3), ParticleSystemShapeMultiModeValue(4), ParticleSystemShapeTextureChannel(4), ParticleSystemShapeType(21), ParticleSystemSimulationSpace(3), ParticleSystemSortMode(7), ParticleSystemStopAction(4), ParticleSystemStopBehavior(2), ParticleSystemSubEmitterProperties(7), ParticleSystemSubEmitterType(5), ParticleSystemTrailMode(2), ParticleSystemTrailTextureMode(5), ParticleSystemTriggerEventType(4), ParticleSystemVertexStream(53), ParticleSystemVertexStreams(16)
- `UnityEngine.ParticleSystem`: Burst(7), ColliderData(2), CollisionModule(29), ColorBySpeedModule(3), ColorOverLifetimeModule(2), CustomDataModule(9), EmissionModule(13), EmitParams(25), ExternalForcesModule(12), ForceOverLifetimeModule(9), InheritVelocityModule(4), LifetimeByEmitterSpeedModule(4), LightsModule(12), LimitVelocityOverLifetimeModule(16), MainModule(46), MinMaxCurve(9), MinMaxGradient(8), NoiseModule(30), Particle(22), PlaybackState, RotationBySpeedModule(9), RotationOverLifetimeModule(8), ShapeModule(48), SizeBySpeedModule(11), SizeOverLifetimeModule(10), SubEmittersModule(18), TextureSheetAnimationModule(24), TrailModule(22), Trails(1), TriggerModule(13), VelocityOverLifetimeModule(24)
- `UnityEngine.ParticleSystemJobs`: IJobParticleSystem(1), IJobParticleSystemExtensions(1), IJobParticleSystemParallelFor(1), IJobParticleSystemParallelForBatch(1), IJobParticleSystemParallelForBatchExtensions(1), IJobParticleSystemParallelForExtensions(1), ParticleSystemJobData(14), ParticleSystemNativeArray3(3), ParticleSystemNativeArray4(4)
- `UnityEngine.VFX`: VFXBatchedEffectInfo(9), VFXCameraBufferTypes(4), VFXCameraXRSettings(3), VFXEventAttribute(25), VFXExposedProperty(2), VFXExpressionValues(12), VFXGraphicsStateCollectionBindings(2), VFXManager(12), VFXOutputEventArgs(2), VFXParticleSystemInfo(4), VFXRenderer, VFXSpace(3), VFXSpawnerCallbacks(3), VFXSpawnerLoopState(4), VFXSpawnerState(12), VisualEffect(70), VisualEffectAsset(9), VisualEffectObject

## FR-API-11 — uGUI, IMGUI, текст, события

Типов: 11 из 80; членов: 69 из 729.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `UnityEngine.GUI` | 38 из 40 | BeginGroup, BeginScrollView, Box, BringWindowToBack, BringWindowToFront, Button, DragWindow, DrawTexture, DrawTextureWithTexCoords, EndGroup, EndScrollView, FocusControl, FocusWindow, GetNameOfFocusedControl, HorizontalScrollbar, HorizontalSlider, Label, ModalWindow, PasswordField, RepeatButton, ScrollTo, SelectionGrid, SetNextControlName, TextArea, TextField, Toggle, Toolbar, UnfocusWindow, VerticalScrollbar, VerticalSlider, Window, backgroundColor, color, contentColor, depth, matrix, skin, tooltip |
| `UnityEngine.RectTransform` | 27 из 32 | Contains, FitInsideCoplanarRectTransform, ForceUpdateRectTransforms, GetLocalBottom, GetLocalCorners, GetLocalLeft, GetLocalRight, GetLocalTop, GetWorldCorners, GetWorldRect, IsCoplanarWith, SetAnchors, SetInsetAndSizeFromParentEdge, SetLocalBottom, SetLocalLeft, SetLocalRight, SetLocalTop, SetPivotAndAnchors, SetPivotWithCounterAdjust, SetSizeWithCurrentAnchors, TryFitInsideCoplanarRectTransform, anchoredPosition3D, drivenByObject, offsetMax, offsetMin, rect, sendChildDimensionsChange |
| `UnityEngine.Canvas` | 27 из 29 | ForceUpdateCanvases, GetDefaultCanvasMaterial, GetDefaultCanvasTextMaterial, GetETC1SupportedCanvasMaterial, additionalShaderChannels, batchingInterval, cachedSortingLayerValue, isRootCanvas, normalizedSortingGridSize, overridePixelPerfect, overrideSorting, pixelPerfect, pixelRect, planeDistance, referencePixelsPerUnit, renderMode, renderOrder, renderingDisplaySize, rootCanvas, sortingGridNormalizedSize, sortingLayerID, sortingLayerName, targetDisplay, updateRectTransformForStandalone, useReflectionProbes, vertexColorAlwaysGammaSpace, worldCamera |
| `UnityEngine.Event` | 18 из 30 | GetEventCount, KeyboardEvent, PopEvent, capsLock, character, commandName, displayIndex, functionKey, isKey, isMouse, keyCode, modifiers, numeric, penStatus, pointerType, pressure, tilt, twist |
| `UnityEngine.EventType` | 18 из 28 | ContextClick, DragExited, DragPerform, DragUpdated, ExecuteCommand, Ignore, MouseEnterWindow, MouseLeaveWindow, TouchDown, TouchEnter, TouchLeave, TouchMove, TouchStationary, TouchUp, ValidateCommand, mouseDown, mouseDrag, mouseUp |
| `UnityEngine.GUIUtility` | 12 из 15 | AlignRectToDevice, ExitGUI, GUIToScreenPoint, GUIToScreenRect, GetStateObject, QueryStateObject, RotateAroundPivot, ScaleAroundPivot, ScreenToGUIPoint, ScreenToGUIRect, hasModalWindow, systemCopyBuffer |
| `UnityEngine.GUILayout` | 9 из 33 | BeginArea, EndArea, HorizontalScrollbar, PasswordField, RepeatButton, SelectionGrid, VerticalScrollbar, VerticalSlider, Window |
| `UnityEngine.EventModifiers` | 4 из 8 | CapsLock, Command, FunctionKey, Numeric |
| `UnityEngine.GUIContent` | 1 из 4 | image |

### Типов нет

- `UnityEngine`: AdditionalCanvasShaderChannels(6), CanvasGroup(5), CanvasRenderer(36), CharacterInfo(19), Display(16), DisplayInfo(8), DrivenRectTransformTracker(4), DrivenTransformProperties(25), ExitGUIException, Font(13), GUIElement(2), GUILayoutUtility(3), GUISettings(5), GUISkin(25), GUIStyle(37), GUIStyleState(3), GUITargetAttribute, HorizontalWrapMode(2), ICanvasRaycastFilter(1), ImagePosition(4), RectOffset(9), RectTransformUtility(11), ScaleMode(3), TextAlignment(3), TextClipping(3), TextGenerationSettings(18), TextGenerator(20), TextGeneratorType(2), TextMesh(12), UICharInfo(2), UILineInfo(4), UIVertex(10), VerticalWrapMode(2)
- `UnityEngine.Accessibility`: AccessibilityHierarchy(11), AccessibilityNode(15), AccessibilityRole(15), AccessibilityScrollDirection(7), AccessibilitySettings(3), AccessibilityState(4), AssistiveSupport(4), IAccessibilityNotificationDispatcher(4), VisionUtility(1)
- `UnityEngine.Accessibility.AssistiveSupport`: ScreenReaderStatusOverride(3)
- `UnityEngine.Canvas`: BatchingInterval(2)
- `UnityEngine.GUI`: GroupScope, ScrollViewScope(2), ToolbarButtonSize(2), WindowFunction
- `UnityEngine.GUILayout`: AreaScope, HorizontalScope, ScrollViewScope(2), VerticalScope
- `UnityEngine.RectTransform`: Axis(2), Edge(4), FitResult(6), ReapplyDrivenProperties
- `UnityEngine.TextCore`: FaceInfo(20), Glyph(7), GlyphClassDefinitionType(5), GlyphMetrics(5), GlyphRect(5)
- `UnityEngine.TextCore.LowLevel`: FontEngine(12), FontEngineError(15), GlyphAdjustmentRecord(2), GlyphLoadFlags(11), GlyphPackingMode(5), GlyphPairAdjustmentRecord(2), GlyphRenderMode(13), GlyphValueRecord(4)

## FR-API-12 — UI Toolkit (рантайм)

Типов: 72 из 437; членов: 133 из 2207.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `UnityEngine.UIElements.VisualElement` | 61 из 96 | AddMeshModifier, BringToFront, ClearBinding, ClearBindings, ClearMeshModifiers, ContainsPoint, ElementAt, FindAncestorUserData, FindCommonAncestor, GetBinding, GetBindingInfos, GetClassNames, GetDataSourceContext, GetFirstAncestorOfType, GetFirstOfType, GetHierarchicalDataSourceContext, HasBinding, IsMarkedForRepaint, PlaceBehind, PlaceInFront, ReleaseResources, RemoveMeshModifier, SendEvent, SendToBack, SetActivePseudoState, SetBinding, SetCheckedPseudoState, Sort, TryGetBinding, TryGetDataSourceContext, TryGetLastBindingToSourceResult, TryGetLastBindingToUIResult, contentContainer, customStyle, dataSource, dataSourcePath, dataSourceType, disablePlayModeTint, disabledUssClassName, experimental, generateVisualContent, hasActivePseudoState, hasCheckedPseudoState, hasDisabledPseudoState, hasEnabledPseudoState, hasFocusPseudoState, hasHoverPseudoState, hasInactivePseudoState, hasRootPseudoState, hierarchy, languageDirection, localBound, paddingRect, panel, resourcesReleased, scaledPixelsPerPoint, this, transform, usageHints, visualTreeAssetSource, … (+1) |
| `UnityEngine.UIElements.ScrollView` | 33 из 35 | ScrollTo, contentAndVerticalScrollUssClassName, contentContainer, contentUssClassName, contentViewport, elasticAnimationIntervalMs, elasticity, hScrollerUssClassName, horizontalPageSize, horizontalScroller, horizontalScrollerVisibility, horizontalVariantContentUssClassName, horizontalVariantUssClassName, horizontalVariantViewportUssClassName, mouseWheelScrollSize, nestedInteractionKind, scrollDecelerationRate, scrollingUssClassName, showHorizontal, showVertical, touchScrollBehavior, ussClassName, vScrollerUssClassName, verticalHorizontalVariantContentUssClassName, verticalHorizontalVariantUssClassName, verticalHorizontalVariantViewportUssClassName, verticalPageSize, verticalScroller, verticalScrollerVisibility, verticalVariantContentUssClassName, verticalVariantUssClassName, verticalVariantViewportUssClassName, viewportUssClassName |
| `UnityEngine.UIElements.Tab` | 19 из 20 | closeButtonUssClassName, closeable, closeableUssClassName, contentContainer, contentUssClassName, draggingUssClassName, iconImage, reorderableItemHandleBarUssClassName, reorderableItemHandleUssClassName, reorderableUssClassName, tabHeader, tabHeaderEmptyImageUssClassName, tabHeaderEmptyLabeUssClassName, tabHeaderImageUssClassName, tabHeaderLabelUssClassName, tabHeaderStandaloneImageUssClassName, tabHeaderUnderlineUssClassName, tabHeaderUssClassName, ussClassName |
| `UnityEngine.UIElements.TabView` | 16 из 16 | GetTab, GetTabHeader, ReorderTab, activeTab, contentContainer, contentContainerUssClassName, contentViewport, headerContainerClassName, nextButtonUssClassName, previousButtonUssClassName, reorderable, reorderableUssClassName, selectedTabIndex, ussClassName, verticalUssClassName, viewportUssClassName |
| `UnityEngine.UIElements.EventBase` | 14 из 23 | Dispose, Init, PostDispatch, PreDispatch, RegisterEventType, bubbles, dispatch, eventTypeId, ignoreDisabledElements, imguiEvent, originalMousePosition, pooled, timestamp, tricklesDown |
| `UnityEngine.UIElements.HelpBox` | 14 из 16 | bottomContainerUssClassName, buttonText, buttonUssClassName, iconErrorUssClassName, iconInfoUssClassName, iconUssClassName, iconWarningUssClassName, iconwarningUssClassName, labelUssClassName, linkHref, linkText, linkUssClassName, topContainerUssClassName, ussClassName |
| `UnityEngine.UIElements.TextElement` | 14 из 15 | MarkDirtyText, MeasureTextSize, PostProcessTextVertices, SetText, displayTooltipWhenElided, emojiFallbackSupport, enableRichText, experimental, isElided, parseEscapeSequences, parsedText, selectableUssClassName, selection, ussClassName |
| `UnityEngine.UIElements.Foldout` | 10 из 11 | SetValueWithoutNotify, checkmarkUssClassName, contentContainer, contentUssClassName, inputUssClassName, textUssClassName, toggleOnLabelClick, toggleUssClassName, ussClassName, value |
| `UnityEngine.UIElements.UIDocument` | 8 из 11 | panelSettings, parentUI, pivot, pivotReferenceSize, position, runtimePanel, worldSpaceSize, worldSpaceSizeMode |
| `UnityEngine.UIElements.Image` | 7 из 8 | image, scaleMode, sourceRect, tintColor, ussClassName, uv, vectorImage |
| `UnityEngine.UIElements.Toggle` | 7 из 7 | checkmarkUssClassName, inputUssClassName, labelUssClassName, mixedValuesUssClassName, noTextVariantUssClassName, textUssClassName, ussClassName |
| `UnityEngine.UIElements.Button` | 6 из 6 | clickable, iconImage, iconOnlyUssClassName, iconUssClassName, imageUSSClassName, ussClassName |
| `UnityEngine.UIElements.FloatField` | 6 из 6 | ApplyInputDeviceDelta, StringToValue, ValueToString, inputUssClassName, labelUssClassName, ussClassName |
| `UnityEngine.UIElements.IntegerField` | 6 из 6 | ApplyInputDeviceDelta, StringToValue, ValueToString, inputUssClassName, labelUssClassName, ussClassName |
| `UnityEngine.UIElements.Length` | 5 из 8 | Auto, IsAuto, IsNone, None, Pixels |
| `UnityEngine.UIElements.VisualTreeAsset` | 5 из 7 | contentHash, importedWithErrors, importedWithWarnings, stylesheets, templateDependencies |
| `UnityEngine.UIElements.SliderInt` | 4 из 4 | inputUssClassName, labelUssClassName, pageSize, ussClassName |
| `UnityEngine.UIElements.TextField` | 4 из 5 | inputUssClassName, labelUssClassName, ussClassName, value |
| `UnityEngine.UIElements.GeometryChangedEvent` | 3 из 4 | GetPooled, Init, oldRect |
| `UnityEngine.UIElements.ListView` | 3 из 5 | destroyItem, itemTemplate, unbindItem |
| `UnityEngine.UIElements.Slider` | 3 из 3 | inputUssClassName, labelUssClassName, ussClassName |
| `UnityEngine.UIElements.StyleSheet` | 3 из 3 | contentHash, importedWithErrors, importedWithWarnings |
| `UnityEngine.UIElements.Vector2Field` | 3 из 3 | inputUssClassName, labelUssClassName, ussClassName |
| `UnityEngine.UIElements.Vector3Field` | 3 из 3 | inputUssClassName, labelUssClassName, ussClassName |
| `UnityEngine.UIElements.WheelEvent` | 3 из 4 | GetPooled, Init, scrollDeltaPerTick |
| `UnityEngine.UIElements.Cursor` | 2 из 2 | hotspot, texture |
| `UnityEngine.UIElements.GroupBox` | 2 из 3 | labelUssClassName, ussClassName |
| `UnityEngine.UIElements.RadioButtonGroup` | 2 из 3 | containerUssClassName, ussClassName |
| `UnityEngine.UIElements.StyleBackground` | 2 из 2 | keyword, value |
| `UnityEngine.UIElements.StyleColor` | 2 из 2 | keyword, value |
| `UnityEngine.UIElements.StyleFloat` | 2 из 2 | keyword, value |
| `UnityEngine.UIElements.StyleLength` | 2 из 2 | keyword, value |
| `UnityEngine.UIElements.TemplateContainer` | 2 из 2 | templateId, templateSource |
| `UnityEngine.UIElements.WhiteSpace` | 2 из 4 | Pre, PreWrap |
| `UnityEngine.UIElements.Box` | 1 из 1 | ussClassName |
| `UnityEngine.UIElements.ClickEvent` | 1 из 1 | Init |
| `UnityEngine.UIElements.ContextClickEvent` | 1 из 1 | Init |
| `UnityEngine.UIElements.EventCallback` | 1 из 1 | Create |
| `UnityEngine.UIElements.FocusInEvent` | 1 из 1 | Init |
| `UnityEngine.UIElements.FocusOutEvent` | 1 из 1 | Init |
| `UnityEngine.UIElements.IVisualElementScheduledItem` | 1 из 9 | ForDuration |
| `UnityEngine.UIElements.Label` | 1 из 1 | ussClassName |
| `UnityEngine.UIElements.PointerDownEvent` | 1 из 1 | Init |
| `UnityEngine.UIElements.PointerEnterEvent` | 1 из 1 | Init |
| `UnityEngine.UIElements.PointerLeaveEvent` | 1 из 1 | Init |
| `UnityEngine.UIElements.PointerMoveEvent` | 1 из 1 | Init |
| `UnityEngine.UIElements.PointerUpEvent` | 1 из 1 | Init |

### Типов нет

- `UnityEngine.TextCore.Text`: AtlasPopulationMode(3), Character, FontFeatureTable(3)
- `UnityEngine.UIElements`: AbstractBaseField(12), AbstractGenericMenu(4), AbstractProgressBar(11), AddressMode(3), AlignmentUtils(3), AlternatingRowBackground(3), Angle(10), AngleUnit(4), AnimationPlayState(2), ArcDirection(2), AuthoringIdPath(4), Background(10), BackgroundPosition(2), BackgroundPositionKeyword(5), BackgroundPropertyHelper(4), BackgroundRepeat(2), BackgroundSize(3), BackgroundSizeType(3), BaseBoolField(5), BaseCompositeField_3(10), BaseFieldMouseDragger(1), BaseListView(35), BaseListViewController(10), BaseMask64Field(2), BasePopupField_2(9), BaseTreeView(31), BaseTreeViewController(28), BaseVerticalCollectionView(47), BindableElement(2), BindablePropertyChangedEventArgs(1), Binding(11), BindingActivationContext(2), BindingContext(4), BindingId(3), BindingInfo(3), BindingLogLevel(3), BindingMode(4), BindingResult(2), BindingSourceSelectionMode(2), BindingStatus(3), BindingUpdateTrigger(3), BlurEvent, BoundsField(5), BoundsIntField(5), CallbackEventHandler(12), CallbackOptions(5), CanStartDragArgs(3), Clickable(12), CollectionViewController(17), CollectionVirtualizationMethod(2), Column(24), ColumnSortingMode(3), Columns(19), ContextType(2), ContextualMenuManager(3), ContextualMenuManipulator(3), ContextualMenuPopulateEvent(4), ConverterGroup(6), ConverterGroups(5), CreationContext(2), CustomBinding(1), CustomStyleResolvedEvent(1), DataBinding(10), DataSourceContext(2), DataSourceContextChanged(4), DeltaSpeed(3), DoubleField(6), DragAndDropData(7), DragAndDropPosition(3), DragEnterEvent(1), DragExitedEvent(2), DragLeaveEvent(1), DragPerformEvent(1), DragUpdatedEvent(2), DragVisualMode(5), DrawData(17), DrawDataEnumerable(1), DrawDataEnumerator(2), DrawPhase(4), DropdownMenu(9), DropdownMenuAction(8), DropdownMenuEventInfo(3), DropdownMenuItem, DropdownMenuSeparator(1), DropdownMenuSizeMode(3), DynamicAtlasCustomFilter, DynamicAtlasFilters(6), DynamicAtlasSettings(7), EasingFunction(1), EasingMode, EnumField(7), EventArg(1), EventCallbackDefinition(2), EventCallbackGroup(3), EventCallback_2, EventDispatcher, EventDispatcherGate(1), EventInterestAttribute, EventInterestOptions(2), ExecuteCommandEvent, ExtraVertexChannels(6), FillGradient(10), FillRule(2), FilterFunction(7), FilterFunctionDefinition(3), FilterFunctionType(10), FilterParameter(3), FilterParameterDeclaration(2), FilterParameterType(2), FilterPassContext(6), FocusChangeDirection(3), FocusController(2), FocusEvent, Focusable(7), FontDefinition(4), GUIDField(3), GenericDropdownMenu(15), GradientType(2), HandleDragAndDropArgs(7), Hash128Field(3), IBindable(2), IBinding(3), IBindingExtensions(1), ICommandEvent(1), ICustomStyle(1), IDataSourceProvider(2), IDataSourceViewHashProvider(1), IDebugPanelChangeReceiver(1), IEventHandler(4), IExperimentalFeatures(1), IFocusEvent(2), IFocusRing(2), IKeyboardEvent(8), IMGUIContainer(6), IMGUIEvent(2), IManipulator(1), IMixedValueSupport(1), IMouseEvent(12), INavigationEvent(6), IPanel(10), IPanelComponent(12), IPointerEvent(25), IResolvedStyle(88), IRuntimePanel(2), IStyle(93), ITextEdition(12), ITextElementExperimentalFeatures(1), ITextSelection(23), ITransform(4), ITransitionEvent(2), IVisualElementScheduler(1), ImmediateModeElement(2), InputEvent(4), KeyboardNavigationManipulator, KeyboardNavigationOperation(12), LanguageDirection(3), LibraryVisibility(3), LineCap(2), LineJoin(3), ListViewController(1), ListViewReorderMode(2), LongField(6), Manipulator(3), ManipulatorActivationFilter(4), Mask64Field(5), MaskField(5), MaterialDefinition(11), MeshGenerationContext(11), MeshGenerationNode(1), MeshModificationCallback, MeshModificationContext(4), MeshWriteData(6), MinMaxSlider(14), MouseButton(3), MouseCaptureController(4), MouseCaptureEvent, MouseCaptureOutEvent, MouseDownEvent(2), MouseEnterEvent(1), MouseEnterWindowEvent(1), MouseLeaveEvent(1), MouseLeaveWindowEvent(2), MouseManipulator(3), MouseMoveEvent(2), MouseOutEvent, MouseOverEvent, MouseUpEvent(2), MultiColumnController(10), MultiColumnListView(7), MultiColumnListViewController(2), MultiColumnTreeView(7), MultiColumnTreeViewController(2), NavigationCancelEvent, NavigationMoveEvent(4), NavigationSubmitEvent, OverflowClipBox(2), Painter2D(29), PanelExtensions(1), PanelInputConfiguration(7), PanelRenderMode(2), PanelRenderer(10), PanelScaleMode(3), PanelScreenMatchMode(3), PanelSettings(27), PanelTextSettings, ParameterBinding(2), PenButton(3), Pivot(9), PivotReferenceSize(2), PointerCancelEvent(1), PointerCaptureEvent, PointerCaptureHelper(4), PointerCaptureOutEvent, PointerId(9), PointerManipulator(2), PointerOutEvent, PointerOverEvent, PointerStationaryEvent(1), PointerType(5), PopupWindow(2), PostProcessingMargins(4), PostProcessingPass(7), RadioButton(6), Ratio(3), RectField(3), RectIntField(3), RegisterUxmlCacheAttribute, RenderType(5), Repeat(4), RepeatButton(2), Rotate(2), RuntimePanelUtils(6), Scale(1), Scroller(16), ScrollerVisibility(3), SetupDragAndDropArgs(3), SliceType(2), SliderDirection(2), SortColumnDescription(4), SortColumnDescriptions(12), SortDirection(2), StartDragArgs(6), StyleBackgroundPosition(2), StyleBackgroundRepeat(2), StyleBackgroundSize(2), StyleCursor(2), StyleFont(2), StyleFontDefinition(2), StyleInt(2), StyleMaterialDefinition(2), StylePropertyName(1), StylePropertyNameCollection(2), StyleRatio(3), StyleRotate(2), StyleScale(2), StyleTextAutoSize(2), StyleTextShadow(2), StyleTransformOrigin(2), StyleTranslate(2), StyleUIAnimationClip(2), TempMeshAllocator(1), TextAutoSize(4), TextAutoSizeMode(2), TextOverflowPosition(3), TextShadow(3), TextureOptions(3), TextureSlotCount(4), ThemeStyleSheet, TimeUnit(2), TimeValue(4), TimerState(4), ToggleButtonGroup(13), ToggleButtonGroupState(14), ToggleButtonGroupStatePropertiesAttribute(3), TooltipEvent(3), TransformOrigin(1), TransformOriginOffset(5), TransitionCancelEvent, TransitionEndEvent, TransitionRunEvent, TransitionStartEvent, Translate(1), TreeView(6), TreeViewController(1), TreeViewExpansionChangedArgs(3), TwoPaneSplitView(7), TwoPaneSplitViewOrientation(2), UIAnimationClip, UIMesh(7), UIRenderer, UIToolkitInputBackendOption(3), UIToolkitInputConfiguration(1), UQuery, UniqueStyleString(11), UnsignedIntegerField(6), UnsignedLongField(6), UsageHints(7), UxmlAttributeAttribute(2), UxmlAttributeNames(4), UxmlChildElementDescription(2), UxmlCreateInstanceMethodAttribute, UxmlDescriptionCache(1), UxmlElementAttribute(3), UxmlEnumeration(2), UxmlIgnoreAttribute, UxmlObjectAttribute, UxmlObjectReferenceAttribute(2), UxmlSerializedData(4), UxmlSerializedDataUtility(1), UxmlTypeReferenceAttribute(1), UxmlTypeRestriction(1), UxmlValueBounds(5), UxmlValueMatches(2), ValidateCommandEvent, Vector2IntField(3), Vector3IntField(3), Vector4Field(3), VectorImage(2), VersionChangeType(23), Vertex(6), VisualElementAssetReferenceTable(4), VisualElementClearOptions(3), VisualElementExtensions(8), VisualElementFocusChangeDirection(3), VisualElementFocusRing(3), VisualElementReference(8), VisualElementStyleSheetSet(8), WorldSpaceSizeMode(2)
- `UnityEngine.UIElements.BaseField_1`: IgnoreValidationScope(1), ValidateValueHandler
- `UnityEngine.UIElements.Columns`: StretchMode(2)
- `UnityEngine.UIElements.DropdownMenuAction`: Status(5)
- `UnityEngine.UIElements.Experimental`: Easing, ITransitionAnimations(7), IValueAnimation(5), PointerDownLinkTagEvent(4), PointerMoveLinkTagEvent(4), PointerOutLinkTagEvent(2), PointerOverLinkTagEvent(4), PointerUpLinkTagEvent(4), StyleValues(29)
- `UnityEngine.UIElements.NavigationMoveEvent`: Direction(7)
- `UnityEngine.UIElements.PanelInputConfiguration`: PanelInputRedirection(3)
- `UnityEngine.UIElements.PanelRenderer`: UIReloadCallback, VersionedUIReloadCallback
- `UnityEngine.UIElements.PostProcessingPass`: ApplyFilterPassSettingsDelegate, ComputeRequiredMarginsDelegate
- `UnityEngine.UIElements.ScrollView`: NestedInteractionKind(3), TouchScrollBehavior(3)
- `UnityEngine.UIElements.StylePropertyNameCollection`: Enumerator(3)
- `UnityEngine.UIElements.TextElement`: Glyph(6), GlyphKind(2), GlyphsEnumerable(2), GlyphsEnumerator(3)
- `UnityEngine.UIElements.TextValueField_1`: TextValueInput(7)
- `UnityEngine.UIElements.UIDocument`: WorldSpaceSizeMode(2)
- `UnityEngine.UIElements.UxmlSerializedData`: UxmlAttributeFlags(3)
- `UnityEngine.UIElements.VisualElement`: Hierarchy(13), MeasureMode(3)
- `UnityEngine.UIElements.VisualElementAssetReferenceTable`: DocumentNode(1), ElementNode(2)
- `UnityEngine.UIElements.VisualElementFocusRing`: DefaultFocusOrder(3)

## FR-API-13 — Ввод и устройства

Типов: 7 из 25; членов: 137 из 546.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `UnityEngine.KeyCode` | 245 из 339 | AltGr, Ampersand, Asterisk, At, BackQuote, Backslash, Break, CapsLock, Caret, Clear, Colon, Comma, Dollar, DoubleQuote, Equals, Exclaim, F13, F14, F15, F16, F17, F18, F19, F20, F21, F22, F23, F24, Greater, Hash, Help, Joystick1Button0, Joystick1Button1, Joystick1Button10, Joystick1Button11, Joystick1Button12, Joystick1Button13, Joystick1Button14, Joystick1Button15, Joystick1Button16, Joystick1Button17, Joystick1Button18, Joystick1Button19, Joystick1Button2, Joystick1Button3, Joystick1Button4, Joystick1Button5, Joystick1Button6, Joystick1Button7, Joystick1Button8, Joystick1Button9, Joystick2Button0, Joystick2Button1, Joystick2Button10, Joystick2Button11, Joystick2Button12, Joystick2Button13, Joystick2Button14, Joystick2Button15, Joystick2Button16, … (+185) |
| `UnityEngine.Input` | 30 из 49 | ClearLastPenContactEvent, GetAccelerationEvent, GetButton, GetButtonDown, GetButtonUp, GetJoystickNames, GetLastPenContactEvent, GetPenEvent, IsJoystickPreconfigured, ResetInputAxes, ResetPenEvents, accelerationEventCount, accelerationEvents, anyKey, anyKeyDown, backButtonLeavesApp, compass, compensateSensors, compositionCursorPos, compositionString, deviceOrientation, eatKeyPressOnTextFieldFocus, imeCompositionMode, imeIsSelected, inputString, location, mousePositionDelta, mousePresent, penEventCount, touchPressureSupported |
| `UnityEngine.Touch` | 3 из 14 | altitudeAngle, azimuthAngle, radiusVariance |
| `UnityEngine.Cursor` | 1 из 3 | SetCursor |

### Типов нет

- `UnityEngine`: AccelerationEvent(2), BatteryStatus(5), CursorMode(2), DeviceOrientation(7), DeviceType(4), IMECompositionMode(3), PenData(7), PenEventType(3), PenStatus(5), PointerType(3), SystemLanguage(44), TouchScreenKeyboard(19), TouchScreenKeyboardType(12), UserAuthorization(2)
- `UnityEngine.TouchScreenKeyboard`: Android(2), InPlaceEditingBehavior(3), InputFieldAppearance(3), Status(4)

## FR-API-14 — Навигация, XR, подсистемы

Типов: 8 из 99; членов: 64 из 693.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `UnityEngine.AI.NavMesh` | 26 из 33 | AddLink, AddNavMeshData, CalculateTriangulation, CreateSettings, FindClosestEdge, GetAreaNames, GetLayerCost, GetLinkOwner, GetNavMeshLayerFromName, GetSettingsByID, GetSettingsByIndex, GetSettingsCount, GetSettingsNameFromID, IsLinkActive, IsLinkOccupied, IsLinkValid, RemoveAllNavMeshData, RemoveLink, RemoveNavMeshData, RemoveSettings, SetLayerCost, SetLinkActive, SetLinkOwner, avoidancePredictionTime, onPreUpdate, pathfindingIterationsPerFrame |
| `UnityEngine.AI.NavMeshAgent` | 18 из 52 | ActivateCurrentOffMeshLink, FindClosestEdge, GetAreaCost, GetLayerCost, Raycast, Resume, SamplePathPosition, SetLayerCost, SetPath, Stop, agentTypeID, currentOffMeshLinkData, isPathStale, navMeshOwner, nextOffMeshLinkData, obstacleAvoidanceType, updateUpAxis, walkableMask |
| `UnityEngine.AI.OffMeshLink` | 6 из 10 | UpdatePositions, autoUpdatePositions, endTransform, navMeshLayer, occupied, startTransform |
| `UnityEngine.AI.NavMeshObstacle` | 5 из 10 | carveOnlyStationary, carvingTimeToStationary, height, radius, velocity |

### Типов нет

- `UnityEngine`: ISubsystem(4), ISubsystemDescriptor(2), IntegratedSubsystem(4), IntegratedSubsystemDescriptor(1), Subsystem(4), SubsystemDescriptor(2), SubsystemManager(4)
- `UnityEngine.AI`: NavMeshBuildDebugFlags(9), NavMeshBuildDebugSettings(1), NavMeshBuildMarkup(8), NavMeshBuildSettings(17), NavMeshBuildSource(7), NavMeshBuildSourceShape(6), NavMeshBuilder(5), NavMeshCollectGeometry(2), NavMeshData(3), NavMeshDataInstance(3), NavMeshLinkData(7), NavMeshLinkInstance(3), NavMeshQueryFilter(4), NavMeshTriangulation(4), ObstacleAvoidanceType(5), OffMeshLinkData(7), OffMeshLinkType(3)
- `UnityEngine.AI.NavMesh`: OnNavMeshPreUpdate
- `UnityEngine.Experimental.AI`: NavMeshLocation(2), NavMeshPolyTypes(2), NavMeshQuery(18), NavMeshWorld(3), PathQueryStatus(11), PolygonId(3)
- `UnityEngine.LightTransport`: BakeProgressState(6), BufferID(2), EventID(1), IDeviceContext(10), IProbeIntegrator(6), ReferenceContext(12)
- `UnityEngine.LightTransport.IProbeIntegrator`: Result(3), ResultType(8)
- `UnityEngine.LightTransport.PostProcessing`: IProbePostProcessor(7)
- `UnityEngine.SubsystemsImplementation`: SubsystemDescriptorStore, SubsystemDescriptorWithProvider(1), SubsystemProvider, SubsystemWithProvider(4)
- `UnityEngine.XR`: Bone(4), CommonUsages(59), Eyes(7), GameViewRenderMode(6), Hand(2), HandFinger(5), HapticCapabilities(6), InputDevice(13), InputDeviceCharacteristics(12), InputDeviceRole(8), InputDevices(5), InputFeatureUsage(3), InputTracking(6), InputTrackingState(8), MeshChangeState(4), MeshGenerationOptions(2), MeshGenerationResult(9), MeshGenerationStatus(5), MeshId(2), MeshInfo(3), MeshTransform(5), MeshVertexAttributes(5), TrackingOriginModeFlags(5), TrackingSpaceType(2), XRDevice(7), XRDisplaySubsystem(44), XRDisplaySubsystemDescriptor(4), XRInputSubsystem(6), XRInputSubsystemDescriptor(1), XRMeshSubsystem(7), XRMeshSubsystemDescriptor, XRMirrorViewBlitMode(8), XRMirrorViewBlitModeDesc(2), XRNode(9), XRNodeState(15), XRSettings(17), XRStats(3)
- `UnityEngine.XR.Provider`: XRStats(1)
- `UnityEngine.XR.XRDisplaySubsystem`: FoveatedRenderingFlags(2), LateLatchNode(3), ReprojectionMode(4), TextureLayout(3), XRBlitParams(8), XRMirrorViewBlitDesc(4), XRRenderParameter(8), XRRenderPass(14)
- `UnityEngine.XR.XRSettings`: StereoRenderingMode(4)

## FR-API-15 — 2D-мир: спрайты, тайлмапы, ландшафт

Типов: 6 из 95; членов: 28 из 771.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `UnityEngine.Tilemaps.Tilemap` | 59 из 79 | AddTileAnimationFlags, AddTileFlags, ClearAllEditorPreviewTiles, ContainsTile, DeleteCells, EditorPreviewBoxFill, EditorPreviewFloodFill, GetAnimationFrame, GetAnimationFrameCount, GetAnimationTime, GetCellCenterLocal, GetCellCenterWorld, GetColliderType, GetEditorPreviewColor, GetEditorPreviewSprite, GetEditorPreviewTile, GetEditorPreviewTileEntityId, GetEditorPreviewTileFlags, GetEditorPreviewTransformMatrix, GetInstantiatedObject, GetObjectToInstantiate, GetSprite, GetTileAnimationFlags, GetTileEntityId, GetTileEntityIdsFromBlockOffset, GetTileEntityIdsFromOffsets, GetTileFlags, GetTiles, GetTilesBlock, GetTilesBlockNonAlloc, GetTilesRangeCount, GetTilesRangeNonAlloc, GetTransformMatrix, GetUsedSprites, GetUsedSpritesCount, GetUsedSpritesNonAlloc, GetUsedTiles, GetUsedTilesNonAlloc, HasEditorPreviewTile, InsertCells, RemoveTileAnimationFlags, RemoveTileFlags, ResizeBounds, SetAnimationFrame, SetAnimationTime, SetColliderType, SetEditorPreviewColor, SetEditorPreviewTile, SetEditorPreviewTransformMatrix, SetTileAnimationFlags, SetTileFlags, SetTilesBlock, editorPreviewOrigin, editorPreviewSize, localBounds, orientation, orientationMatrix, origin, size |
| `UnityEngine.Tilemaps.TilemapRenderer` | 10 из 10 | GetShaderUserValue, SetShaderUserValue, chunkCullingBounds, chunkSize, detectChunkCullingBounds, maskInteraction, maxChunkCount, maxFrameAge, mode, sortOrder |
| `UnityEngine.Grid` | 8 из 8 | GetCellCenterLocal, GetCellCenterWorld, InverseSwizzle, Swizzle, cellGap, cellLayout, cellSize, cellSwizzle |
| `UnityEngine.GridLayout` | 7 из 14 | CellToLocalInterpolated, GetBoundsLocal, GetLayoutCellCenter, LocalToCellInterpolated, LocalToWorld, WorldToLocal, cellSwizzle |
| `UnityEngine.Tilemaps.Tile` | 7 из 8 | GetTileData, OnEnable, OnValidate, flags, gameObject, sprite, transform |
| `UnityEngine.Tilemaps.TileBase` | 7 из 7 | GetTileAnimationData, GetTileData, OnDisable, OnEnable, RefreshTile, StartUp, cachedEntityId |

### Типов нет

- `UnityEngine`: CustomGridBrushAttribute(4), DetailInstanceTransform(6), DetailPrototype(21), DetailRenderMode(3), DetailScatterMode(2), GridBrushBase(14), SecondarySpriteTexture(4), SortingLayer(11), SplatPrototype(6), Sprite(41), SpriteAlignment(10), SpriteDrawMode(3), SpriteMask(9), SpriteMaskInteraction(3), SpriteMeshType(2), SpritePackingMode(2), SpritePackingRotation(5), SpriteParams(3), SpriteRenderer(14), SpriteSortPoint(2), SpriteTileMode(2), Terrain(71), TerrainCallbacks, TerrainChangedFlags(9), TerrainData(78), TerrainExtensions(1), TerrainHeightmapSyncControl(3), TerrainLayer(14), TerrainLayerSmoothnessSource(3), TerrainQualityOverrides(9), TerrainRenderFlags(4), Tree(3), TreeInstance(7), TreeMotionVectorModeOverride(4), TreePrototype(3)
- `UnityEngine.GridBrushBase`: FlipAxis(2), RotationDirection(2), Tool(8)
- `UnityEngine.GridLayout`: CellLayout(4), CellSwizzle(6)
- `UnityEngine.SortingLayer`: LayerCallback
- `UnityEngine.SpriteMask`: MaskSource(2)
- `UnityEngine.Sprites`: DataUtility(4)
- `UnityEngine.Terrain`: MaterialType(4)
- `UnityEngine.TerrainCallbacks`: HeightmapChangedCallback, TextureChangedCallback
- `UnityEngine.TerrainTools`: BrushTransform(10), PaintContext(28), TerrainBuiltinPaintMaterialPasses(6), TerrainPaintUtility(18)
- `UnityEngine.TerrainTools.PaintContext`: ITerrainInfo(8)
- `UnityEngine.TerrainUtils`: TerrainMap(4), TerrainTileCoord(2), TerrainUtility(1)
- `UnityEngine.Tilemaps`: ITilemap(13), TileAnimationData(4), TileAnimationEntityIdData(4), TileAnimationFlags(6), TileChangeData(4), TileData(7), TileFlags(6)
- `UnityEngine.Tilemaps.Tile`: ColliderType(3)
- `UnityEngine.Tilemaps.Tilemap`: Orientation(7), PositionArray(4), SpriteArray(4), SyncTile(3), TileArray(4)
- `UnityEngine.Tilemaps.TilemapRenderer`: DetectChunkCullingBounds(2), Mode(3), SortOrder(4)
- `UnityEngine.U2D`: AngleRangeInfo(4), AtlasPage(2), Light2DBase, ObjectData(2), PixelPerfectRendering(1), ShapeControlPoint(4), SpriteAtlas(6), SpriteAtlasManager(1), SpriteAtlasRuntimeConfig(1), SpriteBlendShapeVertex(4), SpriteBone(7), SpriteDataAccessExtensions(11), SpriteRendererDataAccessExtensions(3), SpriteShapeMetaData(5), SpriteShapeParameters(13), SpriteShapeRenderer(10), SpriteShapeSegment(4), SpriteShapeUtility(2), TextureData(2)

## FR-API-16 — Видео, сеть, загрузка ассетов, ресурсы

Типов: 7 из 70; членов: 15 из 443.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `UnityEngine.Networking.DownloadHandler` | 9 из 14 | CompleteContent, GetData, GetNativeData, GetProgress, GetText, ReceiveContentLength, ReceiveContentLengthHeader, ReceiveData, nativeData |
| `UnityEngine.Networking.DownloadHandlerFile` | 1 из 1 | removeFileOnAbort |
| `UnityEngine.Networking.UploadHandler` | 1 из 4 | progress |

### Типов нет

- `UnityEngine`: ApplicationInstallMode(6), ApplicationSandboxType(4), AssetBundle(25), AssetBundleCreateRequest(1), AssetBundleLoadResult(14), AssetBundleManifest(5), AssetBundleRecompressOperation(5), AssetBundleRequest(2), AssetBundleUnloadOperation(1), BuildCompression(5), Cache(10), CachedAssetBundle(2), Caching(19), CompressionLevel(1), CompressionType(4), ImageConversion(14), MovieTexture(8), NetworkReachability(3), Ping(3), ResourceRequest(1), Resources(13), ResourcesAPI(7), ScreenCapture(3), Security(2), WWW(22)
- `UnityEngine.Networking`: CertificateHandler(2), DownloadHandlerAssetBundle(6), DownloadHandlerAudioClip(5), DownloadHandlerMovieTexture(3), DownloadHandlerScript, DownloadedTextureFlags(4), DownloadedTextureParams(6), HttpForcedVersion(4), IMultipartFormSection(4), MultipartFormDataSection(4), MultipartFormFileSection(4), UnityHttpMessageHandler(3), UnityWebRequest(56), UnityWebRequestAssetBundle(1), UnityWebRequestAsyncOperation(1), UnityWebRequestMultimedia(2), UnityWebRequestTexture(1), UploadHandlerFile
- `UnityEngine.Networking.PlayerConnection`: ConnectionTarget(3), IConnectionState(2), MessageEventArgs(2), PlayerConnection(12)
- `UnityEngine.Networking.UnityWebRequest`: Result(5)
- `UnityEngine.ScreenCapture`: StereoScreenCaptureMode(4)
- `UnityEngine.Video`: Video3DLayout(3), VideoAspectRatio(6), VideoAudioOutputMode(4), VideoClip(13), VideoPlayer(62), VideoRenderMode(5), VideoSource(2), VideoTimeReference(3), VideoTimeSource(2), VideoTimeUpdateMode(3)
- `UnityEngine.Video.VideoPlayer`: ErrorEventHandler, EventHandler, FrameReadyEventHandler, TimeEventHandler

## FR-API-17 — Jobs, Burst, Collections, Mathematics, профилирование

Типов: 2 из 350; членов: 1 из 5184.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `Unity.Mathematics.Random` | 27 из 28 | CreateFromIndex, NextBool, NextBool2, NextBool3, NextBool4, NextDouble, NextDouble2, NextDouble2Direction, NextDouble3, NextDouble3Direction, NextDouble4, NextFloat, NextFloat2, NextFloat2Direction, NextFloat3, NextFloat3Direction, NextFloat4, NextInt, NextInt2, NextInt3, NextInt4, NextQuaternionRotation, NextUInt, NextUInt2, NextUInt3, NextUInt4, state |
| `Unity.VectorGraphics.Scene` | 1 из 1 | Root |

### Типов нет

- `Unity.Burst`: BurstAuthorizedExternalMethodAttribute, BurstCompileAttribute(7), BurstCompiler(6), BurstCompilerOptions(8), BurstDiscardAttribute, BurstExecutionEnvironment(3), BurstRuntime(4), FloatMode(4), FloatPrecision(4), IFunctionPointer(1), NoAliasAttribute, OptimizeFor(5)
- `Unity.Burst.CompilerServices`: Aliasing(2), AssumeRangeAttribute, Constant(1), Hint(3), IgnoreWarningAttribute, Loop(2), SkipLocalsInitAttribute
- `Unity.Burst.CompilerServices.Spmd`: SpmdAttribute
- `Unity.Collections`: Allocator(8), DeallocateOnJobCompletionAttribute, MemoryLabel(2), NativeArrayOptions(2), NativeDisableParallelForRestrictionAttribute, NativeFixedLengthAttribute(1), NativeLeakDetection(1), NativeLeakDetectionMode(3), ReadOnlyAttribute, WriteOnlyAttribute
- `Unity.Collections.LowLevel.Unsafe`: AtomicSafetyErrorType(3), AtomicSafetyHandle(33), DisposeSentinel(3), EnforceJobResult(3), NativeArrayUnsafeUtility(6), NativeContainerAttribute, NativeContainerIsAtomicWriteOnlyAttribute, NativeContainerIsReadOnlyAttribute, NativeContainerSupportsDeallocateOnJobCompletionAttribute, NativeContainerSupportsDeferredConvertListToArray, NativeContainerSupportsMinMaxWriteRestrictionAttribute, NativeDisableContainerSafetyRestrictionAttribute, NativeDisableUnsafePtrRestrictionAttribute, NativeSetClassTypeToNullOnScheduleAttribute, NativeSetThreadIndexAttribute, NativeSliceUnsafeUtility(5), UnsafeUtility(40), WriteAccessRequiredAttribute
- `Unity.Collections.NativeArray_1`: ReadOnly(9)
- `Unity.Content`: ContentNamespace(6)
- `Unity.Hierarchy`: Hierarchy(51), HierarchyCommandList(23), HierarchyExtensions(2), HierarchyFlattened(21), HierarchyFlattenedChildrenEnumerable(2), HierarchyFlattenedNode(8), HierarchyFlattenedNodeChildren(3), HierarchyNode(3), HierarchyNodeChildren(3), HierarchyNodeFlags(5), HierarchyNodeType(2), HierarchyNodeTypeHandler(4), HierarchyNodeTypeHandlerBase(26), HierarchyNodeTypeHandlerBaseEnumerable(1), HierarchyNodeTypeHandlerEnumerable(1), HierarchyPropertyDescriptor(2), HierarchyPropertyStorageType(4), HierarchyPropertyString(4), HierarchySearchFilter(8), HierarchySearchFilterOperator(8), HierarchySearchQueryDescriptor(12), HierarchyTraversalDirection(2), HierarchyUIDInfo(2), HierarchyView(47), HierarchyViewCell(8), HierarchyViewCellDescriptor(9), HierarchyViewColumn(4), HierarchyViewColumnDescriptor(14), HierarchyViewColumnState(4), HierarchyViewDragAndDropHandlingData(10), HierarchyViewDragAndDropSetupData(5), HierarchyViewItem(14), HierarchyViewModel(47), HierarchyViewModelFlagsChangeScope(1), HierarchyViewModelNodesEnumerable(1), HierarchyViewNodesEnumerable(1), HierarchyViewState(7)
- `Unity.Hierarchy.HierarchyFlattened`: Enumerator(2)
- `Unity.Hierarchy.HierarchyFlattenedChildrenEnumerable`: Enumerator(3)
- `Unity.Hierarchy.HierarchyFlattenedNodeChildren`: Enumerator(2)
- `Unity.Hierarchy.HierarchyNodeChildren`: Enumerator(2)
- `Unity.Hierarchy.HierarchyNodeTypeHandlerBaseEnumerable`: Enumerator(3)
- `Unity.Hierarchy.HierarchyNodeTypeHandlerEnumerable`: Enumerator(3)
- `Unity.Hierarchy.HierarchyView`: BindViewItemEventHandler, FlagsChangedEventHandler, GetTooltipEventHandler, PopulateContextMenuEventHandler, SourceHierarchyChangedEventHandler, SourceHierarchyChangingEventHandler, UnbindViewItemEventHandler
- `Unity.Hierarchy.HierarchyViewModel`: Enumerator(2), FlagsChangedEventHandler
- `Unity.Hierarchy.HierarchyViewModelNodesEnumerable`: Enumerator(2)
- `Unity.Hierarchy.HierarchyViewNodesEnumerable`: Enumerator(2)
- `Unity.Hierarchy.HierarchyViewState`: Content(12)
- `Unity.IO.Archive`: ArchiveFileInfo(2), ArchiveFileInterface(2), ArchiveHandle(7), ArchiveStatus(3)
- `Unity.IO.LowLevel.Unsafe`: AssetLoadingSubsystem(10), AsyncReadManager(5), AsyncReadManagerMetrics(8), AsyncReadManagerMetricsFilters(11), AsyncReadManagerRequestMetric(15), AsyncReadManagerSummaryMetrics(22), FileHandle(4), FileInfoResult(2), FileReadType(2), FileState(2), FileStatus(4), Priority(2), ProcessingState(6), ReadCommand(3), ReadCommandArray(2), ReadHandle(8), ReadStatus(5), VirtualFileSystem(1)
- `Unity.IO.LowLevel.Unsafe.AsyncReadManagerMetrics`: Flags(2)
- `Unity.Jobs`: IJob(1), IJobExtensions(5), IJobFor(1), IJobForExtensions(7), IJobParallelFor(1), IJobParallelForExtensions(5), JobHandle(6)
- `Unity.Jobs.LowLevel.Unsafe`: JobHandleUnsafeUtility(1), JobProducerTypeAttribute(1), JobRanges(1), JobType(2), JobsUtility(19), ScheduleMode(4)
- `Unity.Jobs.LowLevel.Unsafe.JobsUtility`: JobScheduleParameters(4)
- `Unity.Loading`: ContentDirectoryHandle(2), ContentFile(7), ContentFileUnloadHandle(2), ContentLoadInterface(6), ContentLoadManager(4), ContentSceneFile(6), ContentSceneParameters(3), LoadableObjectId(2), LoadableSceneId(1), LoadableStatus(4), LoadingStatus(3), SceneLoadingStatus(6)
- `Unity.Mathematics`: AffineTransform(7), RigidTransform(18), bool2(34), bool2x2(6), bool2x3(7), bool2x4(8), bool3(124), bool3x2(6), bool3x3(7), bool3x4(8), bool4(344), bool4x2(6), bool4x3(7), bool4x4(8), double2(35), double2x2(8), double2x3(8), double2x4(9), double3(125), double3x2(7), double3x3(9), double3x4(9), double4(345), double4x2(7), double4x3(8), double4x4(10), float2(35), float2x2(10), float2x3(8), float2x4(9), float3(125), float3x2(7), float3x3(23), float3x4(9), float4(345), float4x2(7), float4x3(8), float4x4(29), half(9), half2(35), half3(125), half4(345), int2(35), int2x2(8), int2x3(8), int2x4(9), int3(125), int3x2(7), int3x3(9), int3x4(9), int4(345), int4x2(7), int4x3(8), int4x4(10), math(219), noise(10), quaternion(18), svd(6), uint2(35), uint2x2(8), uint2x3(8), uint2x4(9), uint3(125), uint3x2(7), uint3x3(9), uint3x4(9), uint4(345), uint4x2(7), uint4x3(8), uint4x4(10)
- `Unity.Mathematics.Geometry`: Math(1), MinMaxAABB(14), Plane(9)
- `Unity.Mathematics.math`: RotationOrder(7), ShuffleComponent(8)
- `Unity.Profiling`: DebugScreenCapture(4), IgnoredByDeepProfilerAttribute, ProfilerCategory(23), ProfilerCategoryColor(17), ProfilerCategoryFlags(2), ProfilerCounterOptions(3), ProfilerFlowEventType(4), ProfilerMarker(4), ProfilerMarkerDataUnit(6), ProfilerRecorder(19), ProfilerRecorderOptions(7), ProfilerRecorderSample(2)
- `Unity.Profiling.LowLevel`: MarkerFlags(13), ProfilerMarkerDataType(11)
- `Unity.Profiling.LowLevel.Unsafe`: ProfilerCategoryDescription(6), ProfilerMarkerData(3), ProfilerRecorderDescription(7), ProfilerRecorderHandle(3), ProfilerUnsafeUtility(34)
- `Unity.Profiling.LowLevel.Unsafe.ProfilerUnsafeUtility`: TimestampConversionRatio(2)
- `Unity.Profiling.Memory`: CaptureFlags(5), MemoryProfiler(2), MemorySnapshotMetadata(1)
- `Unity.Profiling.ProfilerMarker`: AutoScope
- `Unity.Properties`: AttributesScope(1), ConcreteTypeVisitor(1), CreatePropertyAttribute(1), DontCreatePropertyAttribute, ExcludeContext_2(1), GeneratePropertyBagAttribute, GeneratePropertyBagsForAssemblyAttribute, GeneratePropertyBagsForTypeAttribute(1), GeneratePropertyBagsForTypesQualifiedWithAttribute(2), ICollectionPropertyBagVisitor(1), ICollectionPropertyVisitor(1), IDictionaryElementProperty(1), IDictionaryPropertyBagVisitor(1), IDictionaryPropertyVisitor(1), IExcludeContravariantPropertyAdapter_2(1), IExcludePropertyAdapter(1), IExcludePropertyAdapter_2(1), IKeyedProperties_2(1), IListElementProperty(1), IListPropertyBagVisitor(1), IListPropertyVisitor(1), IProperty(6), IPropertyBag(1), IPropertyBagVisitor(1), IPropertyVisitor(1), ISetElementProperty(1), ISetPropertyBagVisitor(1), ISetPropertyVisitor(1), ITypeVisitor(1), IVisitContravariantPropertyAdapter_2(1), IVisitPropertyAdapter(1), IVisitPropertyAdapter_2(1), IndexedCollectionPropertyBag_2(2), InstantiationKind(3), InvalidContainerTypeException(1), InvalidPathException, KeyValuePairPropertyBag_2(1), MissingPropertyBagException(1), PathVisitor(5), PropertyBag(13), PropertyContainer(9), PropertyGetter_2, PropertyPath(16), PropertyPathPart(8), PropertyPathPartKind(3), PropertySetter_2, PropertyVisitor(8), Property_2(11), SetPropertyBagBase_2(1), TypeConversion(3), TypeConverter_2, TypeGenerationOptions(4), TypeTraits(1), TypeUtility(8), VisitContext_2(3), VisitExceptionKind(4), VisitParameters(1), VisitReturnCode(7)
- `Unity.Properties.PropertyCollection_1`: Enumerator(4)
- `Unity.VectorGraphics`: AddressMode(3), BezierContour(2), BezierPathSegment(3), BezierSegment(4), FillMode(2), GradientFill(6), GradientFillType(2), GradientStop(2), IFill(2), Matrix2D(25), PathCorner(3), PathEnding(3), PathProperties(4), PatternFill(4), SVGParser(1), SceneNode(4), Shape(5), SolidFill(3), Stroke(7), TextureFill(4), VectorUtils(47), ViewportOptions(3)
- `Unity.VectorGraphics.SVGParser`: SceneInfo(4)
- `Unity.VectorGraphics.VectorUtils`: Alignment(11), Geometry(9), PackRectItem(4), SceneNodeWorldTransform(4), TessellationOptions(4), TextureAtlas(2)
- `UnityEngine`: Awaitable(10), AwaitableCompletionSource(8)
- `UnityEngine.Profiling`: CustomSampler(3), Profiler(39), ProfilerArea(14), Recorder(9), Sampler(5)

## FR-API-18 — Платформенные и вендорские API

Типов: 1 из 251; членов: 0 из 5322.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `UnityEngine.SocialPlatforms.Range` | 2 из 2 | count, from |

### Типов нет

- `Unity.Burst.Intrinsics`: Arm, Common(5), X86(1), f16(2), v128(76), v128x2(2), v128x3(3), v128x4(4), v256(150), v64(37), v64x2(2), v64x3(3), v64x4(4)
- `Unity.Burst.Intrinsics.Arm`: Neon(2700)
- `Unity.Burst.Intrinsics.Common`: Locality(4), ReadWrite(2)
- `Unity.Burst.Intrinsics.X86`: Avx(191), Avx2(196), Bmi1(15), Bmi2(9), F16C(5), Fma(33), MXCSRBits(21), Popcnt(3), RoundingMode(18), Sse(90), Sse2(188), Sse3(10), Sse4_2(20), Ssse3(17)
- `Unity.Burst.Intrinsics.X86.Avx`: CMP(32)
- `Unity.Burst.Intrinsics.X86.Sse4_2`: SIDD(16)
- `UnityEngine`: AndroidActivityIndicatorStyle(5), AndroidInput(5), AndroidJNI(192), AndroidJNIHelper(13), AndroidJavaClass, AndroidJavaObject(10), AndroidJavaProxy(5), AndroidJavaRunnable, ClusterInput(11), ClusterInputType(4), ClusterNetwork(3), Compass(6), CrashReport(6), D3D12Comparator(6), D3D12DeviceFilterData(11), D3D12DeviceFilterLists(4), D3D12GraphicsDeviceType(3), D3D12GraphicsJobsDeviceFilterData(2), Gyroscope(7), Handheld(7), LocationInfo(6), LocationService(5), LocationServiceStatus(4), Microphone(6), Social(12), StreamingController(4), VulkanDeviceFilterData(7), VulkanDeviceFilterLists(4), VulkanGraphicsJobsDeviceFilterData(2), WebCamDevice(6), WebCamKind(5), WebCamTexture(17), WebGPUComparator(7), WebGPUDeviceFeature(23), WebGPUDeviceFilterData(6), WebGPUDeviceFilterLimit(3), WebGPUDeviceFilterLists(3), WebGPUDeviceLimit(36), WebGPUDeviceType(3)
- `UnityEngine.AMD`: AMDUnityPlugin(2), FSR2CommandExecutionData(14), FSR2CommandInitializationData(7), FSR2Context(2), FSR2Quality(4), FSR2TextureTable(8), FfxFsr2InitializationFlags(8), GraphicsDevice(8)
- `UnityEngine.AdaptivePerformance`: AdaptiveBatching(4), AdaptiveDecals(4), AdaptiveFramerate(5), AdaptiveLOD(4), AdaptiveLayerCulling(4), AdaptiveLut(4), AdaptiveMSAA(4), AdaptivePerformanceConfigurationDataAttribute(2), AdaptivePerformanceGeneralSettings(7), AdaptivePerformanceIndexer(9), AdaptivePerformanceIndexerSettings(3), AdaptivePerformanceLoader(9), AdaptivePerformanceLoaderHelper(6), AdaptivePerformanceManagerSettings(6), AdaptivePerformanceProfilerStats(20), AdaptivePerformanceRenderSettings(11), AdaptivePerformanceScaler(24), AdaptivePerformanceScalerProfile(2), AdaptivePerformanceScalerSettings(19), AdaptivePerformanceScalerSettingsBase(8), AdaptivePhysics(4), AdaptiveResolution(4), AdaptiveShadowCascade(4), AdaptiveShadowDistance(4), AdaptiveShadowQuality(4), AdaptiveShadowmapResolution(4), AdaptiveSorting(4), AdaptiveTransparency(3), AdaptiveViewDistance(4), ClusterInfo(3), Constants(6), FrameTiming(6), Holder(3), IAdaptivePerformance(15), IAdaptivePerformanceSettings(15), IDevelopmentSettings(2), IDevicePerformanceControl(8), IPerformanceModeStatus(1), IPerformanceStatus(3), IThermalStatus(1), LifecycleChangeType(2), LifecycleEventHandler, PerformanceBoostChangeEventArgs(2), PerformanceBoostChangeHandler, PerformanceBottleneck(4), PerformanceBottleneckChangeEventArgs(1), PerformanceBottleneckChangeHandler, PerformanceControlMode(3), PerformanceLevelChangeEventArgs(6), PerformanceLevelChangeHandler, PerformanceMetrics(8), PerformanceMode(6), PerformanceModeEventHandler, ScalerTarget(3), ScalerVisualImpact(3), StateAction(4), ThermalEventHandler, ThermalMetrics(3), WarningLevel(3)
- `UnityEngine.AdaptivePerformance.AdaptivePerformanceProfilerStats`: ScalerInfo(7)
- `UnityEngine.AdaptivePerformance.Basic`: BasicProviderConstants(1), BasicProviderSettings
- `UnityEngine.AdaptivePerformance.Provider`: AdaptivePerformanceSubsystem(7), AdaptivePerformanceSubsystemBase_3(7), AdaptivePerformanceSubsystemDescriptor(1), Feature(16), IApplicationLifecycle(2), IDevicePerformanceLevelControl(5), PerformanceDataRecord(16)
- `UnityEngine.AdaptivePerformance.Provider.AdaptivePerformanceSubsystem`: APProvider(8)
- `UnityEngine.AdaptivePerformance.Provider.AdaptivePerformanceSubsystemDescriptor`: Cinfo(4)
- `UnityEngine.Android`: AndroidApplication(9), AndroidAssetPackConfirmationDialogResult(1), AndroidAssetPackError(13), AndroidAssetPackInfo(6), AndroidAssetPackState(3), AndroidAssetPackStatus(10), AndroidAssetPackUseMobileDataRequestResult(1), AndroidAssetPacks(9), AndroidBuild, AndroidColorModeHdr(3), AndroidColorModeWideColorGamut(3), AndroidConfiguration(26), AndroidDevice(2), AndroidFoldableOcclusionType(2), AndroidFoldableOrientation(2), AndroidFoldableState(2), AndroidFoldingFeature(5), AndroidGame(2), AndroidGameMode(4), AndroidGameState(5), AndroidHardwareKeyboardHidden(3), AndroidHardwareType(1), AndroidKeyboard(4), AndroidKeyboardHidden(3), AndroidLocale(2), AndroidNavigation(5), AndroidNavigationHidden(3), AndroidOrientation(3), AndroidScreenLayoutDirection(2), AndroidScreenLayoutLong(3), AndroidScreenLayoutRound(3), AndroidScreenLayoutSize(5), AndroidTouchScreen(3), AndroidUIModeNight(3), AndroidUIModeType(8), AndroidWindowInsets(5), ApplicationExitInfoProvider(2), ConfirmationDialogAsyncOperation(3), DiagnosticsReporting(1), DownloadAssetPackAsyncOperation(5), ExitReason(17), GetAssetPackStateAsyncOperation(4), IApplicationExitInfo(16), Permission(10), PermissionCallbacks, ProcessImportance(9), RequestToUseMobileDataAsyncOperation(3)
- `UnityEngine.Android.AndroidBuild`: Version(3)
- `UnityEngine.Android.AndroidGame`: Automatic(1)
- `UnityEngine.Android.AndroidWindowInsets`: SystemBarsBehavior(3), Type(2)
- `UnityEngine.Apple`: FrameCapture(6), FrameCaptureDestination(2)
- `UnityEngine.CrashReportHandler`: CrashReportHandler(4)
- `UnityEngine.NVIDIA`: DLSSCommandExecutionData(13), DLSSCommandInitializationData(13), DLSSContext(2), DLSSDebugFeatureInfos(4), DLSSFeatureFlags(7), DLSSPreset(6), DLSSQuality(5), DLSSTextureTable(7), GraphicsDevice(13), GraphicsDeviceDebugView(4), GraphicsDeviceFeature(1), NVUnityPlugin(2), OptimalDLSSSettingsData(7)
- `UnityEngine.SocialPlatforms`: IAchievement(6), IAchievementDescription(7), ILeaderboard(11), ILocalUser(5), IScore(7), ISocialPlatform(11), IUserProfile(5), TimeScope, UserScope, UserState(5)
- `UnityEngine.SocialPlatforms.GameCenter`: GameCenterPlatform(3)
- `UnityEngine.SocialPlatforms.Impl`: UserProfile(1)
- `UnityEngine.UnityConsent`: ConsentState(3), ConsentStatus(3), EndUserConsent(2)
- `UnityEngine.iOS`: ADBannerView(6), ADInterstitialAd(4), ActivityIndicatorStyle(3), Device(14), DeviceGeneration(95), OnDemandResources(2), OnDemandResourcesRequest(4), SystemGestureDeferMode(6)
- `UnityEngine.iOS.ADBannerView`: BannerFailedToLoadDelegate, BannerWasClickedDelegate, BannerWasLoadedDelegate, Layout(12), Type(2)
- `UnityEngine.iOS.ADInterstitialAd`: InterstitialWasLoadedDelegate, InterstitialWasViewedDelegate
- `UnityEngine.tvOS`: Device(8), DeviceGeneration(6), Remote(4)

## Редактор — API редактора (UnityEditor)

Типов: 67 из 1553; членов: 389 из 9588.

### Типы есть, членов не хватает

| Тип | Нет членов | Отсутствуют |
|---|---|---|
| `UnityEditor.AssetDatabase` | 105 из 113 | ActiveRefreshImportMode, AddObjectToAsset, AllowAutoRefresh, AssetPathExists, CanConnectToCacheServer, CanOpenAssetInEditor, CanOpenForEdit, ClearImporterOverride, ClearLabels, CloseCacheServerConnection, Contains, CopyAsset, CopyAssets, CreateAsset, DeleteAsset, DeleteAssets, DesiredWorkerCount, DisallowAutoRefresh, EntityIdsToGUIDs, ExportPackage, ExtractAsset, FindAssetGUIDs, ForceReserializeAssets, ForceToDesiredWorkerCount, GUIDFromAssetPath, GenerateUniqueAssetPath, GetAllAssetBundleNames, GetAssetBundleDependencies, GetAssetDependencyHash, GetAssetOrScenePath, GetAssetPath, GetAssetPathFromTextMetaFilePath, GetAssetPathsFromAssetBundle, GetAssetPathsFromAssetBundleAndAssetName, GetAvailableImporters, GetCacheServerAddress, GetCacheServerEnableDownload, GetCacheServerEnableUpload, GetCacheServerNamespacePrefix, GetCacheServerPort, GetCachedIcon, GetCurrentCacheServerIp, GetDefaultImporter, GetDependencies, GetImplicitAssetBundleName, GetImplicitAssetBundleVariantName, GetImporterOverride, GetImporterType, GetImporterTypes, GetLabels, GetMainAssetTypeAtPath, GetMainAssetTypeFromGUID, GetScriptableObjectsWithMissingScriptCount, GetSubFolders, GetTextMetaFilePathFromAssetPath, GetTypeFromPathAndFileID, GetUnusedAssetBundleNames, GlobalArtifactDependencyVersion, GlobalArtifactProcessedVersion, ImportPackage, … (+45) |
| `UnityEditor.ModelImporter` | 85 из 93 | CreateDefaultMaskForClip, ExtractTextures, GetReferencedClipsForModelPath, HasPreBakeCollisionMesh, SearchAndRemapMaterials, SetPreBakeCollisionMesh, animationCompression, animationPositionError, animationRotationError, animationScaleError, animationWrapMode, autoGenerateAvatarMappingIfUnspecified, avatarSetup, bakeAxisConversion, bakeIK, clipAnimations, defaultClipAnimations, extraExposedTransformPaths, extraUserProperties, fileScale, generateAnimations, generateMeshLods, generateSecondaryUV, humanDescription, humanoidOversampling, importAnimatedCustomProperties, importBlendShapeDeformPercent, importBlendShapeNormals, importBlendShapes, importCameras, importConstraints, importLights, importTangents, importUVs, importVertexColors, importVisibility, importedTakeInfos, indexFormat, isBakeIKSupported, isFileScaleUsed, isReadable, isTangentImportSupported, isUseFileUnitsSupported, keepQuads, materialLocation, materialName, materialSearch, maxBonesPerVertex, maximumMeshLod, meshCompression, meshLodGenerationFlags, meshOptimizationFlags, minBoneWeight, motionNodeName, normalCalculationMode, normalImportMode, normalSmoothingSource, optimizeBones, optimizeGameObjects, optimizeMesh, … (+25) |
| `UnityEditor.TextureImporter` | 66 из 73 | ClearPlatformTextureSettings, DoesSourceTextureHaveAlpha, DoesSourceTextureHaveColor, GetAllowsAlphaSplitting, GetAutomaticFormat, GetDefaultPlatformTextureSettings, GetPlatformTextureSettings, GetSourceTextureWidthAndHeight, IsDefaultPlatformTextureFormatValid, IsPlatformTextureFormatValid, ReadTextureImportInstructions, ReadTextureSettings, SetAllowsAlphaSplitting, SetPlatformTextureSettings, SetTextureSettings, allowAlphaSplitting, alphaIsTransparency, alphaSource, alphaTestReferenceValue, androidETC2FallbackOverride, borderMipmap, compressionQuality, convertToNormalmap, crunchedCompression, fadeout, flipGreenChannel, generateCubemap, generateMipsInLinearSpace, grayscaleToAlpha, heightmapScale, ignoreMipmapLimit, ignorePngGamma, isReadable, lightmap, linearTexture, mipMapBias, mipMapsPreserveCoverage, mipmapFadeDistanceEnd, mipmapFadeDistanceStart, mipmapFilter, mipmapLimitGroupName, normalmap, normalmapFilter, npotScale, qualifiesForSpritePacking, secondarySpriteTextures, spriteBorder, spriteImportMode, spritePackingTag, spritePivot, spritePixelsPerUnit, spritePixelsToUnits, spritesheet, streamingMipmaps, streamingMipmapsPriority, swizzleA, swizzleB, swizzleG, swizzleR, textureCompression, … (+6) |
| `UnityEditor.EditorStyles` | 50 из 50 | boldFont, boldLabel, centeredGreyMiniLabel, colorField, foldout, foldoutHeader, foldoutHeaderIcon, foldoutPreDrop, helpBox, iconButton, inspectorDefaultMargins, inspectorFullWidthMargins, label, largeLabel, layerMaskField, linkLabel, miniBoldFont, miniBoldLabel, miniButton, miniButtonLeft, miniButtonMid, miniButtonRight, miniFont, miniLabel, miniPullDown, miniTextField, numberField, objectField, objectFieldMiniThumb, objectFieldThumb, popup, radioButton, selectionRect, standardFont, textArea, textField, toggle, toggleGroup, toolbar, toolbarButton, toolbarDropDown, toolbarPopup, toolbarSearchField, toolbarTextField, whiteBoldLabel, whiteLabel, whiteLargeLabel, whiteMiniLabel, wordWrappedLabel, wordWrappedMiniLabel |
| `UnityEditor.EditorGUI` | 49 из 73 | BeginFoldoutHeaderGroup, BoundsField, BoundsIntField, CanCacheInspectorGUI, CurveField, DelayedDoubleField, DelayedFloatField, DelayedIntField, DelayedTextField, DoubleField, DrawPreviewTexture, DrawRect, DrawTextureAlpha, DropShadowLabel, DropdownButton, EndFoldoutHeaderGroup, EnumFlagsField, EnumMaskField, EnumMaskPopup, EnumPopup, FocusTextInControl, Foldout, GradientField, HandlePrefixLabel, InspectorTitlebar, IntPopup, LargeSplitButtonWithDropdownList, LayerField, LinkButton, LogarithmicIntSlider, LongField, MaskField, MinMaxSlider, MultiFloatField, MultiIntField, MultiPropertyField, PasswordField, RectField, RectIntField, RenderingLayerMaskField, SelectableLabel, TagField, TextArea, ToggleLeft, Vector2IntField, Vector3IntField, Vector4Field, actionKey, showMixedValue |
| `UnityEditor.SceneView` | 45 из 50 | AddAdditionalSettings, AddCameraMode, AddOverlayToActiveView, AlignViewToObject, AlignWithView, ClearUserDefinedCameraModes, Frame, FrameLastActiveSceneView, FrameSelected, GetAdditionalSettings, GetAllSceneCameras, GetBuiltinCameraMode, IsCameraDrawModeEnabled, IsCameraDrawModeSupported, LookAt, LookAtDirect, MoveToView, RemoveOverlayFromActiveView, ResetCameraSettings, SetSceneViewShaderReplace, SupportsStageHandling, audioPlay, camera, cameraDistance, cameraMode, cameraSettings, cameraViewport, drawGizmos, in2DMode, isRotationLocked, isUsingSceneFiltering, lastActiveSceneViewChanged, lastSceneViewRotation, m_AudioPlay, m_RenderMode, m_ValidateTrueMetals, renderMode, rotation, sceneLighting, sceneViewState, sceneViews, selectedOutlineColor, showGrid, size, validateTrueMetals |
| `UnityEditor.HandleUtility` | 44 из 48 | AddControl, CalcLineTranslation, ClosestPointToArc, ClosestPointToDisc, ClosestPointToPolyLine, DecodeSelectionId, DistancePointBezier, DistancePointLine, DistancePointToLine, DistancePointToLineSegment, DistanceToArc, DistanceToCircle, DistanceToCone, DistanceToCube, DistanceToDisc, DistanceToLine, DistanceToPolyLine, DistanceToRectangle, EncodeSelectionId, FindNearestVertex, GUIPointToScreenPixelCoordinate, GUIPointToWorldRay, GetOverlappingObjects, GetPickingIncludeExcludeEntityIdList, GetPickingIncludeExcludeList, GetSelectionOutlineIncludeExcludeEntityIdList, GetSelectionOutlineIncludeExcludeList, PickAllObjects, PickGameObject, PickRectObjects, PlaceObject, PointOnLineParameter, PopCamera, ProjectPointLine, PushCamera, RaySnap, RegisterRenderPickingCallback, UnregisterRenderPickingCallback, WorldPointToSizedRect, WorldToGUIPointWithDepth, acceleration, nearestControl, niceMouseDelta, niceMouseDeltaZoom |
| `UnityEditor.EditorGUILayout` | 41 из 68 | BeginBuildTargetSelectionGrouping, BeginFadeGroup, BeginFoldoutHeaderGroup, BeginToggleGroup, BoundsField, BoundsIntField, CurveField, DelayedDoubleField, DelayedFloatField, DelayedIntField, DoubleField, DropdownButton, EditorToolbar, EditorToolbarForTarget, EndBuildTargetSelectionGrouping, EndFadeGroup, EndFoldoutHeaderGroup, EndToggleGroup, EnumFlagsField, EnumMaskField, EnumMaskPopup, GetControlRect, GradientField, InspectorTitlebar, IntPopup, LayerField, LinkButton, LongField, MaskField, MinMaxSlider, PasswordField, PrefixLabel, RectField, RectIntField, RenderingLayerMaskField, SelectableLabel, TagField, ToolContextToolbar, ToolContextToolbarForTarget, Vector2IntField, Vector3IntField |
| `UnityEditor.SerializedProperty` | 41 из 81 | CountInProperty, CountRemaining, DataEquals, DeleteCommand, DuplicateCommand, EqualContents, GetDictionaryIgnoredEntries, GetEndProperty, GetEnumerator, GetFixedBufferElementAtIndex, Parent, animationCurveValue, arrayElementType, boundsIntValue, boundsValue, boxedValue, contentHash, entityIdValue, exposedReferenceValue, fixedBufferSize, gradientValue, guidValue, hash128Value, isDefaultOverride, isFixedBuffer, isInstantiatedPrefab, managedReferenceFieldTypename, managedReferenceFullTypename, managedReferenceId, managedReferenceValue, minArraySize, numericType, objectReferenceEntityIdValue, prefabOverride, quaternionValue, rectIntValue, rectValue, uintValue, ulongValue, vector2IntValue, vector3IntValue |
| `UnityEditor.EditorGUIUtility` | 39 из 46 | AddCursorRect, CommandEvent, DrawColorSwatch, DrawCurveSwatch, DrawRegionSwatch, FindTexture, GetBuiltinSkin, GetFlowLayoutedRects, GetIconForObject, GetIconSize, GetMainWindowPosition, GetObjectPickerControlID, GetObjectPickerObject, HasObjectThumbnail, IconContent, IsDisplayReferencedByCameras, Load, LoadRequired, LookLikeControls, LookLikeInspector, ObjectContent, PingObject, PixelsToPoints, PointsToPixels, QueueGameViewInputEvent, RenderGameViewCameras, SetIconForObject, SetIconSize, SetMainWindowPosition, ShowObjectPicker, TrIconContent, TrTextContentWithIcon, editingTextField, hierarchyMode, isProSkin, pixelsPerPoint, systemCopyBuffer, textFieldHasSelection, whiteTexture |
| `UnityEditor.EditorUtility` | 39 из 49 | ClearDefaultParentObject, ClearDirty, CollectDeepHierarchy, CollectDependencies, CompressCubemapTexture, CompressTexture, CopySerialized, CopySerializedIfDifferent, CopySerializedManagedFieldsOnly, CreateGameObjectWithHideFlags, DisplayPopupMenu, EntityIdToObject, FormatBytes, GetDirtyCount, GetObjectEnabled, InstanceIDToObject, IsDirty, IsRunningUnderCPUEmulation, IsUnityExtensionsInitialized, IsValidUnityYAML, NaturalCompare, OpenFilePanel, OpenFilePanelWithFilters, OpenPropertyEditor, RequestScriptReload, SaveFilePanel, SaveFilePanelInProject, SaveFolderPanel, SetCameraAnimateMaterials, SetCameraAnimateMaterialsTime, SetCustomDiffTool, SetDefaultParentObject, SetObjectEnabled, SetSelectedRenderState, SetSelectedWireframeHidden, UnloadUnusedAssetsImmediate, UpdateGlobalShaderProperties, activePlayModeTint, scriptCompilationFailed |
| `UnityEditor.EditorApplication` | 37 из 55 | DirtyHierarchyWindowSorting, LoadLevelAdditiveAsyncInPlayMode, LoadLevelAdditiveInPlayMode, LoadLevelAsyncInPlayMode, LoadLevelInPlayMode, LockReloadAssemblies, MarkSceneDirty, NewEmptyScene, NewScene, OpenProject, OpenScene, OpenSceneAdditive, SaveAssets, SaveCurrentSceneIfUserWantsTo, SaveScene, SetTemporaryProjectKeepPath, UnlockReloadAssemblies, UpdateMainWindowTitle, applicationContentsPath, applicationToolsPath, contextualPropertyMenu, currentScene, hierarchyWindowChanged, hierarchyWindowItemByEntityIdOnGUI, hierarchyWindowItemOnGUI, isCreateFromTemplate, isFocused, isRemoteConnected, isSceneDirty, isTemporaryProject, modifierKeysChanged, projectWindowChanged, projectWindowItemByEntityIdOnGUI, projectWindowItemInstanceOnGUI, projectWindowItemOnGUI, scriptingRuntimeVersion, searchChanged |
| `UnityEditor.Handles` | 36 из 72 | ClearCamera, CylinderHandleCap, Disc, DrawAAConvexPolygon, DrawBezier, DrawCamera, DrawDottedLines, DrawGizmos, DrawOutline, DrawSelectionFrame, DrawSolidRectangleWithOutline, DrawTexture3DSDF, DrawTexture3DSlice, DrawTexture3DVolume, FreeRotateHandle, GetMainGameViewSize, MakeBezierPoints, ScaleHandle, ScaleSlider, ScaleValueHandle, SetCamera, ShouldRenderGizmos, Slider2D, SnapAngleValue, SnapScaleValue, SnapToGrid, SnapValue, TransformHandle, UIColliderHandleColor, currentCamera, elementColor, elementPreselectionColor, elementSelectionColor, preselectionColor, secondaryColor, zTest |
| `UnityEditor.Progress` | 30 из 45 | ClearRemainingTime, EnumerateItems, GetCountPerStatus, GetCurrentStep, GetEndDateTime, GetId, GetName, GetOptions, GetParentId, GetPriority, GetProgressById, GetRemainingTime, GetRunningProgressCount, GetStartDateTime, GetStepLabel, GetTimeDisplayMode, GetTotalSteps, GetUpdateDateTime, IsPausable, Pause, RegisterPauseCallback, Resume, SetPriority, SetRemainingTime, SetStepLabel, SetTimeDisplayMode, ShowDetails, UnregisterPauseCallback, globalProgress, globalRemainingTime |
| `UnityEditor.EditorWindow` | 22 из 45 | BeginWindows, DiscardChanges, EndWindows, FocusWindowIfItsOpen, GetExtraPaneTypes, GetWindowWithRect, OnBackingScaleFactorChanged, SaveChanges, SendEvent, ShowAsDropDown, ShowModal, ShowModalUtility, ShowTab, TryGetOverlay, dataModeController, hasUnsavedChanges, maximized, overlayCanvas, rootVisualElement, saveChangesMessage, wantsLessLayoutEvents, wantsMouseEnterLeaveWindow |
| `UnityEditor.Editor` | 21 из 29 | CreateCachedEditor, CreateCachedEditorWithContext, CreateEditor, CreateEditorWithContext, CreateInspectorGUI, CreatePreview, DiscardChanges, DrawFoldoutInspector, DrawHeader, DrawPreview, GetInfoString, GetPreviewTitle, HasPreviewGUI, OnInteractivePreviewGUI, OnPreviewGUI, OnPreviewSettings, RenderStaticPreview, SaveChanges, ShouldHideOpenButton, hasUnsavedChanges, saveChangesMessage |
| `UnityEditor.Overlays.Overlay` | 19 из 23 | Close, CreateContent, CreatePanelContent, RefreshPopup, Undock, collapsed, collapsedIcon, containerWindow, defaultSize, displayed, floating, floatingPosition, isInToolbar, layout, maxSize, minSize, rootVisualElement, size, ussClassName |
| `UnityEditor.Build.Reporting.BuildSummary` | 18 из 23 | GetSubtarget, assetBundleOptions, buildContentOptions, buildEndedAt, buildManifestHash, buildName, buildProfileGuid, buildProfilePath, buildSessionGuid, buildStartedAt, buildType, contentSourceBuildSessionGuid, dataPath, guid, options, platformGroup, totalErrors, totalTime |
| `UnityEditor.SerializedPropertyType` | 17 из 32 | AnimationCurve, Bounds, BoundsInt, EntityId, ExposedReference, FixedBufferSize, GUID, Gradient, Hash128, LoadableObjectId, LoadableSceneId, ManagedReference, Quaternion, RectInt, RenderingLayerMask, Vector2Int, Vector3Int |
| `UnityEditor.SettingsProvider` | 17 из 23 | FocusLost, GetSearchKeywordsFromGUIContentProperties, GetSearchKeywordsFromPath, GetSearchKeywordsFromSerializedObject, HasSearchInterest, OnActivate, OnDeactivate, OnFooterBarGUI, OnInspectorUpdate, OnTitleBarGUI, Repaint, activateHandler, deactivateHandler, footerBarGuiHandler, hasSearchInterestHandler, inspectorUpdateHandler, titleBarGuiHandler |
| `UnityEditor.Undo` | 15 из 29 | AddComponent, ClearAll, ClearUndo, FlushUndoRecordObjects, GetCurrentGroupName, MoveGameObjectToScene, RegisterChildrenOrderUndo, RegisterImporterUndo, RevertAllDownToGroup, RevertAllInCurrentGroup, SetSiblingIndex, isProcessing, postprocessModifications, undoRedoEvent, willFlushUndoRecord |
| `UnityEditor.Overlays.OverlayAttribute` | 13 из 17 | defaultDockIndex, defaultDockPosition, defaultDockZone, defaultHeight, defaultLayout, defaultWidth, group, maxHeight, maxWidth, minHeight, minWidth, priority, ussName |
| `UnityEditor.UIElements.ColorField` | 12 из 12 | colorContainerUssClassName, colorUssClassName, eyeDropperUssClassName, gradientContainerUssClassName, hdr, hdrLabelUssClassName, inputUssClassName, labelUssClassName, mixedValueColorUssClassName, showAlpha, showEyeDropper, ussClassName |
| `UnityEditor.AssetImporters.AssetImportContext` | 11 из 18 | DependsOnCustomDependency, GetArtifactData, GetArtifactFilePath, GetObjects, GetOutputArtifactFilePath, GetReferenceToAssetMainObject, GetResultPath, SetOutputArtifactData, SetOutputArtifactFile, mainObject, selectedBuildTarget |
| `UnityEditor.Selection` | 11 из 21 | GetFiltered, GetTransforms, RegisterCustomHandler, SetActiveObjectWithContext, SetCustomSelection, UnregisterCustomHandler, activeContext, activeEntityId, activeInstanceID, entityIds, instanceIDs |
| `UnityEditor.AssetImporter` | 10 из 13 | AddRemap, GetExternalObjectMap, GetImportLog, RemoveRemap, SetAssetBundleNameAndVariant, SupportsRemappedAssetType, assetBundleName, assetBundleVariant, importSettingsMissing, userData |
| `UnityEditor.AudioImporter` | 9 из 10 | ClearSampleSettingOverride, ContainsSampleSettingsOverride, GetOverrideSampleSettings, SetOverrideSampleSettings, ambisonic, compressionBitrate, defaultSampleSettings, loadInBackground, preloadAudioData |
| `UnityEditor.Build.Reporting.BuildReport` | 9 из 11 | GetFiles, GetLatestReport, GetRootAssetPaths, LoadReport, SummarizeErrors, contentSummary, packedAssets, scenesUsingAssets, strippingInfo |
| `UnityEditor.TextureImporterType` | 8 из 11 | Cookie, Cursor, DirectionalLightmap, GUI, Image, Lightmap, Shadowmask, SingleChannel |
| `UnityEditor.SerializedObject` | 7 из 17 | CopyFromSerializedProperty, CopyFromSerializedPropertyIfDifferent, SetIsDifferentCacheDirty, UpdateIfDirtyOrScript, context, forceChildVisibility, maxArraySizeForMultiEditing |
| `UnityEditor.EditorTools.ToolManager` | 6 из 9 | IsActiveContext, IsActiveTool, RefreshAvailableTools, RestorePreviousPersistentTool, SetActiveContext, activeContextType |
| `UnityEditor.ObjectNames` | 6 из 7 | GetClassName, GetDragAndDropTitle, GetInspectorTitle, GetUniqueName, GetUniqueObjectName, SetNameSmart |
| `UnityEditor.EditorTools.EditorTool` | 4 из 11 | PopulateMenu, SetHidden, gridSnapEnabled, isHidden |
| `UnityEditor.AssetImporters.ScriptedImporterAttribute` | 3 из 6 | AllowCaching, AutoSelect, overrideFileExtensions |
| `UnityEditor.LightmapEditorSettings.FilterMode` | 3 из 3 | Advanced, Auto, None |
| `UnityEditor.SearchService.Scene` | 3 из 3 | EngineScope, RegisterEngine, UnregisterEngine |
| `UnityEditor.AssetPostprocessor` | 2 из 7 | GetVersion, context |
| `UnityEditor.ModelImporterAnimationType` | 2 из 4 | Human, Legacy |
| `UnityEditor.PropertyDrawer` | 2 из 7 | CreatePropertyGUI, preferredLabel |
| `UnityEditor.AssetImporters.ScriptedImporter` | 1 из 2 | SupportsRemappedAssetType |
| `UnityEditor.Build.Reporting.BuildResult` | 1 из 5 | Pending |
| `UnityEditor.CustomEditor` | 1 из 1 | isFallback |
| `UnityEditor.ModelImporterMaterialImportMode` | 1 из 3 | ImportStandard |
| `UnityEditor.ModelImporterNormals` | 1 из 3 | None |
| `UnityEditor.Overlays.IMGUIOverlay` | 1 из 2 | CreatePanelContent |
| `UnityEditor.ShortcutManagement.ShortcutAttribute` | 1 из 1 | displayName |

### Типов нет

- `Unity.CodeEditor`: CodeEditor(13), IExternalCodeEditor(7)
- `Unity.CodeEditor.CodeEditor`: Installation(2)
- `Unity.GraphToolkit.Editor`: BlockNode(2), ContextNode(8), DataTypeStyleMapper(1), DataTypeStyleMapperAttribute, Graph(27), GraphAttribute(2), GraphDatabase(7), GraphLogAction(2), GraphLogger(3), GraphOptions(4), GraphToolbarElementAttribute(3), IConstantNode(3), IErrorsAndWarnings(3), IGraphWindow(1), IInputPortBuilder(1), INode(22), INodeExtensions(1), INodeOption(6), IOptionBuilder(7), IOutputPortBuilder(1), IPort(11), ISubgraphNode(1), ITypedInputPortBuilder(1), IVariable(11), IVariableNode(1), Node(26), NodeAttribute(4), PortCapacity(3), PortConnectorUI(2), PortDirection(3), SortMethod(2), SubgraphAttribute(1), Untyped, UseWithContextAttribute(1), UseWithGraphAttribute(1), VariableKind(3), Wire(8)
- `Unity.GraphToolkit.Editor.GraphVisualization`: Context(12), GraphMotion(3), NodeReference(6), PortReference(7), Registry(2), WireReference(9)
- `Unity.GraphToolkit.Editor.Node`: IOptionDefinitionContext(1), IPortDefinitionContext(2)
- `Unity.Hierarchy.Editor`: HierarchyGameObjectHandler(4), HierarchySceneHandler(3), HierarchySubSceneAuthoringHandler(5), HierarchyViewCellDescriptorAttribute(3), HierarchyViewColumnDescriptorAttribute(2), HierarchyWindow(3)
- `Unity.Hierarchy.Editor.HierarchyWindow`: BindViewEventHandler, BindViewItemEventHandler, GetTooltipEventHandler, PopulateContextMenuEventHandler, UnbindViewEventHandler, UnbindViewItemEventHandler
- `Unity.Multiplayer.Editor`: EditorMultiplayerRolesManager(14)
- `Unity.Multiplayer.Editor.EditorMultiplayerRolesManager`: AutomaticSelection(4)
- `Unity.Multiplayer.Editor.EditorMultiplayerRolesManager.AutomaticSelection`: Server(3)
- `Unity.PlayMode.Editor`: PlayModeScenario, PlayModeScenarioManager(4), PlayModeScenarioState(4)
- `Unity.Profiling.Editor`: ProfilerCounterDescriptor(4), ProfilerModule(2), ProfilerModuleChartType(3), ProfilerModuleMetadataAttribute(3), ProfilerModuleViewController(3)
- `Unity.ProjectAuditor.Editor`: AnalysisParams(11), AnalysisResult(4), Areas(15), AsyncProgressState, CodeAnalysisFlags(7), CodeOptimization(2), CompilationMode(4), DependencyNode(3), Descriptor(20), DescriptorId(8), DiagnosticParams(8), IProgress(8), IssueCategory(29), Location(9), LogLevel(3), ProjectAuditor(5), Report(11), ReportItem(22), Rule(4), Severity(10), UpgradeProperties(3)
- `Unity.ProjectAuditor.Editor.AssetAnalysis`: AssetDependencyNode, ShaderDependencyNode, TextureDependencyNode
- `Unity.ProjectAuditor.Editor.Core`: AnalysisContext(4), AnimationModuleAnalyzer, AssetAnalysisContext(1), AssetsModuleAnalyzer(1), AudioClipAnalysisContext(6), AudioClipModuleAnalyzer(1), CodeModuleAnalyzer, CodeModulePrecompiledAssemblyAnalyzer(1), DescriptorExtensions(1), DiagnosticParameterAttribute(6), GameObjectAnalysisContext(2), GameObjectModuleAnalyzer(2), GameObjectSource(2), MaterialAnalysisContext(2), MaterialModuleAnalyzer(1), MeshAnalysisContext(4), MeshModuleAnalyzer(1), ModuleAnalyzer(1), PackageAnalysisContext(1), PackagesModuleAnalyzer(1), PrecompiledAssemblyAnalysisContext(2), ReportItemBuilder(7), SettingsAnalysisContext, SettingsModuleAnalyzer(1), ShaderAnalysisContext(2), ShaderModuleAnalyzer(1), SpriteAtlasAnalysisContext(5), SpriteAtlasModuleAnalyzer(1), TextureAnalysisContext(5), TextureModuleAnalyzer(1)
- `Unity.ProjectAuditor.Editor.Modules`: AnimationClipAnalysisContext(1), AnimationClipAnalyzer(1)
- `Unity.ProjectAuditor.Editor.Utils`: Formatting(10)
- `Unity.VectorGraphics.Editor`: SVGImporter(30), SVGType(5), TessellationMode(2)
- `UnityEditor`: ActionOnDotNetUnhandledException(2), AndroidApplicationEntry(2), AndroidArchitecture(4), AndroidAssetPackImporter(1), AndroidAutoRotationBehavior(2), AndroidBlitType(3), AndroidBuildSystem(3), AndroidBuildType(3), AndroidCreateSymbols(3), AndroidDeviceFilterData(7), AndroidDisplayOptions(2), AndroidETC2Fallback(3), AndroidETC2FallbackOverride(4), AndroidGamepadSupportLevel(4), AndroidMinification(3), AndroidPreferredDataLocation(2), AndroidPreferredInstallLocation(3), AndroidSdkVersions(13), AndroidShowActivityIndicatorOnLoading(5), AndroidSplashScreenScale(3), AndroidSystemBarsBehavior(2), AndroidTargetDevice(2), AndroidWindowInsetsType(3), AnimationClipCurveData(4), AnimationMode(13), AnimationModeDriver, AnimationUtility(31), AnimationWindow(8), ApiCompatibilityLevel(8), AppleMobileArchitecture(3), AppleMobileArchitectureSimulator(3), ApplicationTitleDescriptor(7), ArrayUtility(12), AscentCalculationMode(3), AssemblyReloadEvents, AssetBundleBuild(4), AssetDatabaseLoadOperation(1), AssetDeleteResult(3), AssetModificationProcessor, AssetMoveResult(3), AssetPathToGUIDOptions(2), AssetPipelineMode(2), AssetPostprocessorStaticVariableIgnoreAttribute, AssetPreview(6), AssetSettingsProvider(9), AudioCurveRendering(4), AudioImporterSampleSettings(6), AudioSampleRateSetting(3), BrokenPrefabAsset(3), BuildAssetBundleOptions(15), BuildAssetBundlesParameters(6), BuildContentDirectoryParameters(6), BuildContentOptions(7), BuildOptions(27), BuildPipeline(13), BuildPlayerOptions(9), BuildPlayerWindow(3), BuildPlayerWithProfileOptions(4), BuildTarget(27), BuildTargetGroup(16), CacheServer(2), CacheServerConnectionChangedParameters, CacheServerMode(3), CacheServerValidationMode(4), CallbackOrderAttribute, CameraEditor(6), CameraEditorUtils(10), CameraProjectionCache(4), CanAppendBuild(3), ChangeAssetObjectPropertiesEventArgs(4), ChangeChildrenOrderEventArgs(3), ChangeGameObjectOrComponentPropertiesEventArgs(3), ChangeGameObjectParentEventArgs(8), ChangeGameObjectStructureEventArgs(3), ChangeGameObjectStructureHierarchyEventArgs(3), ChangeRootOrderEventArgs(3), ChangeSceneEventArgs(1), ClipAnimationInfoCurve(2), ClipAnimationMaskType(3), ClipboardUtility(3), CloudProjectSettings(11), CloudProjectSettingsEventManager(1), ColorPickerHDRConfig(4), ComputeShaderImporter(1), ConsoleWindowUtility(1), ConvertToPrefabInstanceSettings(6), CoppaCompliance(3), CreateAssetObjectEventArgs(4), CreateGameObjectHierarchyEventArgs(3), CustomEditorForRenderPipelineAttribute, CustomPivotMode(3), CustomPivotRotation(3), CustomPreviewAttribute, D3D11FullscreenMode(2), D3D9FullscreenMode(2), DDSImporter(1), DataMode(4), DataModeChangeEventArgs(2), DecoratorDrawer(5), DeeplinkHandlerAttribute(1), DefaultAsset, DefaultLightingExplorerExtension(12), DestroyAssetObjectEventArgs(4), DestroyGameObjectHierarchyEventArgs(5), DialogIconType(3), DialogOptOutDecisionType(3), DialogResult(3), DragAndDrop(15), DragAndDropVisualMode(6), DragAndDropWindowTarget(4), DrawCameraMode(44), EditorAnalytics(5), EditorAnalyticsSessionInfo(7), EditorAssembliesCompatibilityLevel(3), EditorBuildSettings(6), EditorBuildSettingsScene(2), EditorCurveBinding(10), EditorDialog(6), EditorJsonUtility(2), EditorPrefs(11), EditorSelectedRenderState(3), EditorSettings(42), EditorSkin(3), EditorSnapSettings(13), EditorUserBuildSettings(60), EditorUserSettings(16), EditorWindowTitleAttribute(3), EnterPlayModeOptions(3), ExportPackageOptions(5), FilePathAttribute, FileUtil(14), FontRenderingMode(4), FontTextureCase(6), ForceReserializeAssetsOptions(3), GameObjectUtility(19), GenericMenu(7), GfxThreadingMode(7), GizmoInfo(8), GizmoUtility(7), GlobalObjectId(16), GraphicsJobMode(3), GridPalette(3), Help(5), HierarchyDropFlags(6), HighlightSearchMode(5), Highlighter(7), HyperLinkClickedEventArgs(1), IApplyRevertPropertyContextMenuItemProvider(4), ICameraLensData(10), IDataModeController(3), IHVImageFormatImporter(10), IHasCustomMenu(1), ILightingExplorerExtension(3), ITerrainLayerCustomUI(1), IconKind(6), Il2CppCompilerConfiguration(3), Il2CppLTOMode(3), Il2CppStacktraceInformation(2), ImportAssetOptions(6), InSceneAssetInformation(2), InSceneAssetUtility(4), InitializeOnEnterPlayModeAttribute, InsecureHttpOption(3), InteractionMode(2), L10n(1), LODUtility(1), LightEditor(5), LightingDataAsset(5), LightingExplorerExtensionAttribute, LightingExplorerTab, LightingExplorerTableColumn, LightingWindowEnvironmentSection(3), LightingWindowTab(11), LightmapBakeQuality(2), LightmapEditorSettings(36), LightmapParameters(21), Lightmapping(39), LineEndingsMode(3), LoadableObjectIdEditorUtility(3), LoadableSceneIdEditorUtility(3), LocalizationAttribute, LocalizationGroup(2), MacFullscreenMode(2), ManagedCodeVariant(4), ManagedReferenceMissingType(5), ManagedStrippingLevel(5), MaterialEditor(63), MaterialProperty(15), MaterialPropertyDrawer(3), Menu(3), MeshDeformation(3), MeshLodUtility(1), MeshOptimizationFlags(3), MeshPreview(6), MeshUtility(5), MobileTextureSubtarget(6), ModelImporterAnimationCompression(4), ModelImporterAvatarSetup(3), ModelImporterClipAnimation(28), ModelImporterGenerateAnimations(5), ModelImporterHumanoidOversampling(4), ModelImporterIndexFormat(3), ModelImporterMaterialLocation(2), ModelImporterMaterialName(4), ModelImporterMaterialSearch(3), ModelImporterMeshCompression(4), ModelImporterNormalCalculationMode(5), ModelImporterNormalSmoothingSource(4), ModelImporterSecondaryUVMarginMethod(2), ModelImporterSkinWeights(2), ModelImporterTangentSpaceMode(3), ModelImporterTangents(5), ModelImporterUVs(10), MonoImporter(8), MonoScript(3), MouseCursor(20), NormalMapEncoding(2), ObjectChangeEventStream(18), ObjectChangeEvents, ObjectChangeKind(14), ObjectFactory(5), ObjectMatchMode(3), ObjectPreview(13), ObjectReferenceKeyframe(2), PauseState(2), PhysicsDebugWindow, PhysicsEditorMeshExtensions(2), PhysicsVisualizationSettings(68), PickingIncludeExcludeEntityIdList(5), PickingIncludeExcludeList(5), PivotManager(6), PivotMode(3), PivotRotation(4), PlatformIcon(10), PlatformIconKind, PlayModeWindow(6), PlayerConnectionInitiateMode(3), PlayerSettings(196), PluginImporter(25), PopupWindow(4), PopupWindowContent(6), PrefabAssetType(5), PrefabInstanceStatus(4), PrefabOverridesOptions(8), PrefabReplacingSettings(4), PrefabType(8), PrefabUnpackMode(2), PrefabUtility(86), PreferenceItem, PreprocessorOverride(3), ProfilerWindow(11), PropertyModification(4), ProvisioningProfileType(3), QNXOsVersion(2), RayTracingFeatureFlags(3), RemoveAssetOptions(2), RenderPickingArgs(5), RenderPickingResult(4), RenderPickingType(2), ReplacePrefabOptions(3), ResolutionDialogSetting(3), SceneAsset, SceneViewCameraWindow(3), SceneVisibilityManager(21), ScriptCallOptimizationLevel(2), ScriptCompiler(2), ScriptableWizard(7), ScriptingImplementation(3), ScriptingRuntimeVersion(2), SelectionMode(7), SemanticMergeMode(1), SerializationUtility(4), SerializedPropertyNumericType(11), SessionState(24), SettingsProviderGroupAttribute, SettingsService(5), ShaderData(7), ShaderGUI(7), ShaderImporter(6), ShaderInclude(1), ShaderIncludePathAttribute, ShaderInfo(4), ShaderMessage(8), ShaderPrecisionModel(2), ShaderUtil(55), SketchUpImportCamera(9), SketchUpImportScene(2), SketchUpImporter(5), SpeedTreeImporter(39), SplashScreenStyle(2), SpriteImportMode(4), SpriteMetaData(5), SpritePackerMode(7), SpriteTessellationMethod(2), StandaloneBuildSubtarget(2), StaticEditorFlags(8), StaticOcclusionCulling(8), StaticOcclusionCullingVisualization(6), StatusQueryOptions(3), StereoRenderingPath(3), StrippingLevel(4), TakeInfo(7), TerrainDetailMeshRenderMode(2), TerrainDetailMeshWizard(2), TerrainDetailTextureWizard(2), TerrainLayerInspector(5), TerrainLayerUtility(7), TerrainWizard(2), TextureCompressionFormat(8), TextureCompressionQuality(3), TextureImporterAlphaSource(3), TextureImporterCompression(4), TextureImporterCubemapConvolution(3), TextureImporterFormat(83), TextureImporterGenerateCubemap(5), TextureImporterMipFilter(2), TextureImporterNPOTScale(4), TextureImporterNormalFilter(2), TextureImporterPlatformSettings(12), TextureImporterRGBMMode(4), TextureImporterSettings(59), TextureImporterShape(4), TextureImporterSingleChannelComponent(2), TextureImporterSwizzle(10), TextureResizeAlgorithm(2), TileBaseEditor(1), TileEditor(2), Tool(8), Tools(12), TransformUtils(4), TrueTypeFontImporter(13), TypeCache(4), UIOrientation(5), UndoPropertyModification(3), UndoRedoInfo(3), UnwrapParam(5), Unwrapping(2), UpdatePrefabInstancesEventArgs(3), VertexChannelCompressionFlags(9), VideoBitrateMode(3), VideoClipImporter(29), VideoCodec(4), VideoDeinterlaceMode(3), VideoEncodeAspectRatio(2), VideoEncodingProfile(3), VideoImporterTargetSettings(8), VideoResizeMode(8), VideoSpatialQuality(3), ViewTool(5), VisionOSSdkVersion(2), WSABuildAndRunDeployTarget(2), WSABuildType(3), WSASubtarget(4), WSAUWPBuildType(3), WebGLClientBrowserType(6), WebGLCompressionFormat(3), WebGLDebugSymbolMode(3), WebGLExceptionSupport(4), WebGLLinkerTarget(3), WebGLMemoryGrowthMode(3), WebGLPowerPreference(3), WebGLTextureSubtarget(4), WebGLWasmArithmeticExceptions(2), WindowsBuildAndRunDeployTarget(3), WindowsGamepadBackendHint(3), XboxBuildSubtarget(3), XcodeBuildConfig(2), XcodeProjectType(2), iOSAppInBackgroundBehavior(3), iOSBackgroundMode(14), iOSBuildType(2), iOSDeviceRequirement(1), iOSLaunchScreenImageType(3), iOSLaunchScreenType(6), iOSSdkVersion(2), iOSShowActivityIndicatorOnLoading(3), iOSStatusBarStyle(3), iOSTargetDevice(3), iOSTargetOSVersion(12), tvOSSdkVersion(2), tvOSTargetOSVersion(3)
- `UnityEditor.AI`: NavMeshBuilder(7), NavMeshEditorHelpers(2), NavMeshVisualizationSettings(1)
- `UnityEditor.Actions`: ContextMenuUtility(6), EditorAction(4), EditorActionResult(2)
- `UnityEditor.AdaptivePerformance.Editor`: AdaptivePerformanceBuildUtils(4), AdaptivePerformanceGeneralSettingsPerBuildTarget(5), AdaptivePerformancePackageInitializationBase(7), AdaptivePerformanceSupportedBuildTargetAttribute(2), ProviderSettingsEditor(20)
- `UnityEditor.AdaptivePerformance.Editor.Metadata`: AdaptivePerformancePackageMetadataStore(2), BuildProfileProviderContainer(1), IAdaptivePerformanceLoaderMetadata(4), IAdaptivePerformancePackage(2), IAdaptivePerformancePackageMetadata(7)
- `UnityEditor.AdaptivePerformance.Simulator.Editor`: SimulatorAdaptivePerformanceSubsystem(14), SimulatorProviderConstants(1), SimulatorProviderLoader(9), SimulatorProviderSettings(1), SimulatorProviderSettingsEditor(2)
- `UnityEditor.AdaptivePerformance.Simulator.Editor.SimulatorAdaptivePerformanceSubsystem`: SimulatorProvider(32)
- `UnityEditor.AdaptivePerformance.UI.Editor`: UsageDial(3)
- `UnityEditor.Advertisements`: AdvertisementSettings(9)
- `UnityEditor.Analytics`: AnalyticsSettings(7)
- `UnityEditor.Analytics.AnalyticsSettings`: RequireInBuildDelegate
- `UnityEditor.Android`: IPostGenerateGradleAndroidProject(1)
- `UnityEditor.AnimatedValues`: AnimBool(3), AnimFloat(1), AnimQuaternion(1), AnimVector3(1)
- `UnityEditor.AnimationUtility`: CurveModifiedType, OnCurveWasModified, TangentMode(5)
- `UnityEditor.Animations`: AnimatorCondition(3), AnimatorConditionMode(6), AnimatorController(22), AnimatorControllerLayer(12), AnimatorLayerBlendingMode(2), AnimatorState(22), AnimatorStateMachine(26), AnimatorStateTransition(8), AnimatorTransition, AnimatorTransitionBase(8), BlendTree(10), BlendTreeType(5), ChildAnimatorState(2), ChildAnimatorStateMachine(2), ChildMotion(7), CurveFilterOptions(6), GameObjectRecorder(11), StateMachineBehaviourContext(3), TransitionInterruptionSource(5)
- `UnityEditor.AssemblyReloadEvents`: AssemblyReloadCallback
- `UnityEditor.AssetDatabase`: AssetEditingScope(1), ImportPackageCallback, ImportPackageFailedCallback, RefreshImportMode(2)
- `UnityEditor.AssetImporter`: SourceAssetIdentifier(2)
- `UnityEditor.AssetImporters`: AssetImporterEditor(22), CameraDescription(9), CollectImportedDependenciesAttribute(2), FBXMaterialDescriptionPreprocessor, ImportLog(1), ImportLogFlags(3), LightDescription(9), MaterialDescription(9), ScriptedImporterEditor, SketchupMaterialDescriptionPreprocessor, SourceTextureInformation(4), SpriteImportData(8), TextureGenerationOutput(6), TextureGenerationSettings(9), TextureGenerator(1), TexturePropertyDescription(5), ThreeDSMaterialDescriptionPreprocessor
- `UnityEditor.AssetImporters.AssetImporterEditor`: ApplyRevertButtonContainer
- `UnityEditor.AssetImporters.ImportLog`: ImportLogEntry(5)
- `UnityEditor.AssetPackage`: ExportPackageParameters(4), Package(2)
- `UnityEditor.AudioCurveRendering`: AudioCurveAndColorEvaluator, AudioCurveEvaluator, AudioMinMaxCurveAndColorEvaluator
- `UnityEditor.Build`: BuildCallbackContext(3), BuildCallbackVersionAttribute(1), BuildHistory(18), BuildPipelineContext(2), BuildPlayerContext(3), BuildPlayerProcessor(2), BuildReportSummary(23), DefaultLaunchReport(2), IActiveBuildTargetChanged(1), IFilterBuildAssemblies(1), ILaunchReport(2), IPostBuildPlayerScriptDLLs(1), IPostprocessBuild(1), IPostprocessBuildWithContext(1), IPostprocessLaunch(1), IPreprocessBuild(1), IPreprocessBuildWithContext(1), IPreprocessComputeShaders(1), IPreprocessShaders(1), IProcessScene(1), IProcessSceneWithReport(1), IUnityLinkerProcessor(1), Il2CppCodeGeneration(2), LaunchResult(4), NamedBuildTarget(24), OSArchitecture(4), OverrideTextureCompression(4)
- `UnityEditor.Build.Content`: AssetBundleInfo(2), AssetLoadInfo(4), BuildReferenceMap(8), BuildSettings(5), BuildUsageCache(1), BuildUsageTagGlobal, BuildUsageTagSet(8), ContentBuildFlags(6), ContentBuildInterface(24), ContentBuildProfileEvent(4), DependencyType(4), ExternalFileReference(3), FileType(4), GameManagerDependencyInfo(3), ObjectIdentifier(12), ObjectSerializedInfo(3), PreloadInfo(1), ProfileCaptureOptions(2), ProfileEventType(3), ResourceFile(3), SceneBundleInfo(2), SceneDependencyInfo(4), SceneLoadInfo(3), SerializationInfo(2), SerializedLocation(3), WriteCommand(3), WriteManagerParameters(3), WriteParameters(7), WriteResult(6), WriteSceneParameters(8)
- `UnityEditor.Build.Player`: PlayerBuildInterface(1), ScriptCompilationOptions(3), ScriptCompilationResult(2), ScriptCompilationSettings(5), TypeDB(5)
- `UnityEditor.Build.Profile`: BuildAutomationSettings(8), BuildProfile(15), BuildProfileSettingsProvider(4), BuildProfileSettingsProviderAttribute, InstalledPlatformInfo(2)
- `UnityEditor.Build.Reporting`: AssetStats(5), BuildFile(4), BuildStep(4), BuildStepMessage(2), BuildType(3), CommonRoles(26), ContentSummary(10), PackedAssetInfo(6), PackedAssets(3), ScenesUsingAsset(2), ScenesUsingAssets(1), StrippingInfo(2), TypeStats(4)
- `UnityEditor.BuildPlayerWindow`: BuildMethodException, DefaultBuildMethods(2)
- `UnityEditor.Callbacks`: DidReloadScripts, OnOpenAssetAttribute, OnOpenAssetAttributeMode(2), PostProcessBuildAttribute, PostProcessSceneAttribute, RunAfterAssemblyAttribute(1), RunAfterClassAttribute(1), RunAfterPackageAttribute(1), RunBeforeAssemblyAttribute(1), RunBeforeClassAttribute(1), RunBeforePackageAttribute(1)
- `UnityEditor.CameraEditor`: Settings(53)
- `UnityEditor.Categorization`: CategorizationExtensions(1), ICategorizable(1), IOrdering(2)
- `UnityEditor.Compilation`: AssembliesType(3), Assembly(10), AssemblyBuilder(15), AssemblyBuilderFlags(3), AssemblyBuilderStatus(3), AssemblyDefinitionException(1), AssemblyDefinitionPlatform(5), AssemblyDefinitionReferenceType(2), AssemblyFlags(2), CodeOptimization(3), CompilationPipeline(20), CompilerMessage(5), CompilerMessageType(3), PrecompiledAssemblyException(1), ReferencesOptions(2), RequestScriptCompilationOptions(2), ResponseFileData(5), ScriptCompilerOptions(12)
- `UnityEditor.Compilation.CompilationPipeline`: PrecompiledAssemblySources(6)
- `UnityEditor.Connect`: CoppaDrawer(2), IProjectEditorDrawer(1), ProjectBindDrawer(2)
- `UnityEditor.CrashReporting`: CrashReportingSettings(3)
- `UnityEditor.DeviceSimulation`: DeviceSimulator, DeviceSimulatorPlugin(5), TouchEvent(3)
- `UnityEditor.DragAndDrop`: HierarchyDropHandler, HierarchyDropHandlerV2, InspectorDropHandler, ProjectBrowserDropHandler, ProjectBrowserDropHandlerV2, SceneDropHandler
- `UnityEditor.EditorApplication`: CallbackFunction, HierarchyWindowItemByEntityIdCallback, HierarchyWindowItemCallback, ProjectWindowItemByEntityIdCallback, ProjectWindowItemCallback, ProjectWindowItemInstanceCallback, SerializedPropertyCallbackFunction
- `UnityEditor.EditorGUI`: ChangeCheckScope(1), DisabledGroupScope, DisabledScope, IndentLevelScope, MixedValueScope, PropertyScope(1), PropertyVisibility(2)
- `UnityEditor.EditorGUILayout`: FadeGroupScope(1), HorizontalScope(1), ScrollViewScope(2), ToggleGroupScope(1), VerticalScope(1)
- `UnityEditor.EditorGUIUtility`: IconSizeScope, PropertyCallbackScope(1)
- `UnityEditor.EditorSettings`: NamingScheme(3)
- `UnityEditor.EditorTools`: CreationToolsGroup, CustomPivotAttribute(6), EditorToolContext(10), EditorToolContextAttribute(1), EditorToolOwnerAttribute(1), GameObjectToolContext, IDrawSelectedHandles(1), ISupportsEditorTools(1), ToolAttribute(9)
- `UnityEditor.Embree`: GpuBvhBuildOptions(5), GpuBvhBuildQuality(3), GpuBvhPrimitiveDescriptor(3)
- `UnityEditor.EngineDiagnostics`: EngineDiagnosticsSettings(1)
- `UnityEditor.Events`: UnityEventTools(16)
- `UnityEditor.Experimental`: ArtifactID(2), ArtifactKey(3), AssetDatabaseExperimental(6), ImportResultID(4), Lightmapping(9), RenderSettings(1)
- `UnityEditor.Experimental.GraphView`: Attacher(7), Blackboard(13), BlackboardField(7), BlackboardRow(1), BlackboardSection(5), Capabilities(12), ClickSelector(3), ContentDragger(8), ContentZoomer(11), Direction(2), Dragger(8), Edge(18), EdgeConnector(1), EdgeControl(22), EdgeDragHelper(9), EdgeManipulator(9), EventPropagation(2), FreehandSelector(2), GraphElement(27), GraphElementScopeExtensions(1), GraphSelection(4), GraphView(63), GraphViewBlackboardWindow(4), GraphViewChange(4), GraphViewEditorWindow(3), GraphViewMinimapWindow(4), GraphViewToolWindow(7), GridBackground, Group(7), ICollectibleElement(1), IDropTarget(6), IDroppable(1), IEdgeConnectorListener(2), IResizable(2), ISearchWindowProvider(2), ISelectable(6), ISelection(4), IconBadge(9), MiniMap(8), Node(18), NodeCreationContext(3), Orientation(2), Pill(5), Placemat(13), PlacematContainer(8), Port(28), RectUtils(3), RectangleSelector(3), ResizableElement, Resizer(1), ResizerDirection(4), Scope(20), SearchTreeEntry(4), SearchTreeGroupEntry, SearchWindow(1), SearchWindowContext(3), SelectionDragger(5), SelectionDropper(8), ShortcutDelegate, ShortcutHandler(2), StackNode(20), StickyNote(11), StickyNoteChange(5), StickyNoteChangeEvent(2), StickyNoteFontSize(4), StickyNoteTheme(2), TokenNode(4)
- `UnityEditor.Experimental.GraphView.BlackboardSection`: CanAcceptDropDelegate
- `UnityEditor.Experimental.GraphView.GraphView`: AskUser(2), CanPasteSerializedDataDelegate, DeleteSelectionDelegate, ElementResized, FrameType(3), GraphViewChanged, Layer, SerializeGraphElementsDelegate, UnserializeAndPasteDelegate, ViewTransformChanged
- `UnityEditor.Experimental.GraphView.Placemat`: MinSizePolicy(2)
- `UnityEditor.Experimental.GraphView.PlacematContainer`: CycleDirection(2)
- `UnityEditor.Experimental.GraphView.Port`: Capacity(2)
- `UnityEditor.Experimental.Licensing`: EntitlementGroupInfo, EntitlementInfo(1), LicensingUtility(5)
- `UnityEditor.Experimental.Rendering`: IScriptableBakedReflectionSystem(7), IScriptableBakedReflectionSystemStageNotifier(3), SceneStateHash(3), ScriptableBakedReflectionSystem(7), ScriptableBakedReflectionSystemSettings(1)
- `UnityEditor.FilePathAttribute`: Location(2)
- `UnityEditor.GenericMenu`: MenuFunction, MenuFunction2
- `UnityEditor.GridPalette`: CellSizing(2)
- `UnityEditor.HandleUtility`: PickGameObjectCallback, PlaceObjectDelegate, RenderPickingCallback, ResolvePickingCallback, ResolvePickingWithWorldPositionCallback
- `UnityEditor.Handles`: CapFunction, DrawingScope(3), PositionHandleIds, RotationHandleIds, SizeFunction
- `UnityEditor.HardwareProfiles`: DefaultDeviceFilter(6), DefaultWorkarounds(3), GenericHardwareDescription, GraphicsAPI(3), ProfileDatabase(2), ProfileDeviceFilter(7), ProfileWorkarounds(3), SpecificHardwareDescription, State(3)
- `UnityEditor.IMGUI.Controls`: AdvancedDropdown(4), AdvancedDropdownItem(8), AdvancedDropdownState, ArcHandle(16), BoxBoundsHandle(2), CapsuleBoundsHandle(5), JointAngularLimitHandle(21), MultiColumnHeader(25), MultiColumnHeaderState(8), PrimitiveBoundsHandle(14), SearchField(6), SphereBoundsHandle(3), TreeView(29), TreeViewInternal(1), TreeViewItem(3), TreeViewSelectionOptions(3), TreeViewState
- `UnityEditor.IMGUI.Controls.CapsuleBoundsHandle`: HeightAxis(3)
- `UnityEditor.IMGUI.Controls.MultiColumnHeader`: DefaultGUI(3), DefaultStyles(4), HeaderCallback
- `UnityEditor.IMGUI.Controls.MultiColumnHeaderState`: Column(12)
- `UnityEditor.IMGUI.Controls.PrimitiveBoundsHandle`: Axes(5), HandleDirection(6)
- `UnityEditor.IMGUI.Controls.SearchField`: SearchFieldCallback
- `UnityEditor.IMGUI.Controls.TreeView`: CanStartDragArgs(2), DragAndDropArgs(4), GetNewSelectionFunction, RowGUIArgs(10)
- `UnityEditor.IMGUI.Controls.TreeView_1`: DefaultGUI(5), DefaultStyles(7), DoFoldoutCallback, GetNewSelectionFunction, RenameEndedArgs(4), SetupDragAndDropArgs(1)
- `UnityEditor.Inspector.GraphicsSettingsInspectors`: GraphicsSettingsInspectorUtility(2)
- `UnityEditor.LightEditor`: Settings(64)
- `UnityEditor.LightingExplorerTableColumn`: ComparePropertiesDelegate, CopyPropertiesDelegate, DataType(7), OnGUIDelegate
- `UnityEditor.LightmapEditorSettings`: DenoiserType(4), FilterType(3), Lightmapper(3), Sampling(2)
- `UnityEditor.LightmapParameters`: AntiAliasingSamples(3)
- `UnityEditor.Lightmapping`: AdditionalBakeDelegate, BakeDelegate, BakeOnSceneLoadMode(2), GIWorkflowMode(3), InputExtractionFunction, OnCompletedFunction, OnStartedFunction
- `UnityEditor.Localization.Editor`: LocalizationGroup(2)
- `UnityEditor.MPE`: ChannelClient(16), ChannelClientInfo(3), ChannelClientScope(1), ChannelInfo(2), ChannelScope, ChannelService(16), EventDataSerialization(2), EventService(12), ProcessEvent(4), ProcessLevel(2), ProcessService(10), ProcessState(4), RoleProviderAttribute(3)
- `UnityEditor.MaterialProperty`: PropFlags(8), PropType(6)
- `UnityEditor.Media`: AudioTrackAttributes(3), H264EncoderAttributes(3), MediaEncoder(3), MediaRational(8), MediaTime(3), VP8EncoderAttributes(1), VideoTrackAttributes(5), VideoTrackEncoderAttributes(6)
- `UnityEditor.MemoryProfiler`: Connection(2), FieldDescription(4), MemorySection(2), MemorySnapshot(1), PackedGCHandle(1), PackedMemorySnapshot(7), PackedNativeType(2), PackedNativeUnityEngineObject(9), TypeDescription(11), VirtualMachineInformation(7)
- `UnityEditor.MemoryProfiler.PackedNativeUnityEngineObject`: ObjectFlags(3)
- `UnityEditor.MemoryProfiler.TypeDescription`: TypeFlags(3)
- `UnityEditor.MeshLodUtility`: LodGenerationFlags(1)
- `UnityEditor.Networking.PlayerConnection`: ConnectedPlayer(2), EditorConnection(11), PlayerConnectionGUI(1), PlayerConnectionGUILayout(1), PlayerConnectionGUIUtility(1)
- `UnityEditor.ObjectChangeEventStream`: Builder(14)
- `UnityEditor.ObjectChangeEvents`: ObjectChangeEventsHandler
- `UnityEditor.Overlays`: DockPosition(2), DockZone(9), DynamicPanelBehavior(2), ICreateHorizontalToolbar(1), ICreateToolbar(1), ICreateVerticalToolbar(1), ISupportsOverlaysWithFilter(1), ITransientOverlay(1), Layout(4), OverlayCanvas(10), OverlayCanvasSettingsAttribute(5), OverlayToolbar(1), SaveData, ToolbarOverlay(4)
- `UnityEditor.PackageManager`: AuthorInfo(3), BuildUtilities(1), Client(12), DependencyInfo(2), Error(2), ErrorCode(7), Events, GitInfo(2), IShouldIncludeInBuildCallback(2), LogLevel(6), PackOperationResult(1), PackageCollection(1), PackageInfo(31), PackageRegistrationEventArgs(4), PackageSource(7), RegistryInfo(3), RepositoryInfo(4), StatusCode(3), VersionsInfo(7)
- `UnityEditor.PackageManager.Requests`: AddAndRemoveRequest, AddRequest, ClearCacheRequest, EmbedRequest, ListRequest, PackRequest, RemoveRequest(1), Request(3), ResetToEditorDefaultsRequest, SearchRequest(1)
- `UnityEditor.PackageManager.UI`: IPackageManagerExtension(4), PackageManagerExtensions(1), Sample(9), SampleImportEventData(4)
- `UnityEditor.PackageManager.UI.Sample`: ImportOptions(4)
- `UnityEditor.PhysicsVisualizationSettings`: FilterWorkflow(2), MeshColliderType(2), QueryFilter(10)
- `UnityEditor.PlayModeWindow`: PlayModeViewTypes(2)
- `UnityEditor.Playables`: PlayableOutputEditorExtensions(1), Utility(1)
- `UnityEditor.PlayerSettings`: Android(55), Facebook, PS4, SplashScreen(13), SplashScreenLogo(5), Switch, VisionOS(3), WSA(31), WSAApplicationForegroundText(2), WSAApplicationShowName(5), WSACapability(38), WSADefaultTileSize(3), WSAFileTypeAssociations(2), WSAImageScale(10), WSAImageType(7), WSAInputSource(3), WSASupportedFileType(2), WSATargetFamily(7), WebGL(26), iOS(38), tvOS(6)
- `UnityEditor.PlayerSettings.SplashScreen`: AnimationMode(3), DrawMode(2), UnityLogoStyle(2)
- `UnityEditor.PlayerSettings.WSA`: Declarations(2)
- `UnityEditor.PluginImporter`: IncludeInBuildDelegate
- `UnityEditor.PrefabUtility`: EditPrefabContentsScope(2), PrefabInstanceUpdated
- `UnityEditor.Presets`: DefaultPreset(5), DefaultPresetSelectorReceiver(2), Preset(22), PresetSelector(2), PresetSelectorReceiver(2), PresetType(3)
- `UnityEditor.Profiling`: FrameDataView(41), HierarchyFrameDataView(54), IProfilerFrameTimeViewSampleSelectionController(5), ProfilerCategoryInfo(4), ProfilerEditorUtility(1), ProfilerTimeSampleSelection(9), RawFrameDataView(22)
- `UnityEditor.Profiling.FrameDataView`: GfxResourceInfo(3), MarkerInfo(5), MarkerMetadataInfo(3), MethodInfo(3), UnityObjectInfo(5), UnityObjectNativeTypeInfo(2)
- `UnityEditor.Profiling.HierarchyFrameDataView`: ViewModes(4)
- `UnityEditor.Profiling.Memory.Experimental`: ConnectionEntries(3), FieldDescriptionEntries(5), GCHandleEntries(2), ManagedMemorySectionEntries(3), NativeAllocationEntries(8), NativeAllocationSiteEntries(4), NativeCallstackSymbolEntries(3), NativeMemoryLabelEntries(2), NativeMemoryRegionEntries(7), NativeObjectEntries(10), NativeRootReferenceEntries(5), NativeTypeEntries(3), ObjectFlags(3), ObjectFlagsExtensions(3), PackedMemorySnapshot(24), TypeDescriptionEntries(10), TypeFlags(3), TypeFlagsExtensions(3), VirtualMachineInformation(6)
- `UnityEditor.Profiling.RawFrameDataView`: FlowEvent(3)
- `UnityEditor.Progress`: Item(41), Options(6), Priority(5), Status(5), TimeDisplayMode(3)
- `UnityEditor.ProjectWindowCallback`: AssetCreationEndAction(4), EndNameEditAction(2)
- `UnityEditor.Purchasing`: PurchasingSettings(1)
- `UnityEditor.Rendering`: AlbedoSwatchInfo(4), BatchRendererGroupStrippingMode(3), EditorCameraUtils(3), EditorGraphicsSettings(19), IRenderPipelineGraphicsSettingsContextMenu(2), IRenderPipelineGraphicsSettingsContextMenu2(2), LightBaker(2), LightProbeGroupEditorUtility(5), PlatformShaderSettings(4), RenderPipelineEditorUtility(7), RenderPipelineGraphicsSettingsEditorUtility(4), RenderingLayersLimitSettings(2), ScriptableRenderPipelineExtensionAttribute(1), ShaderCompilerData(6), ShaderCompilerMessageSeverity(2), ShaderCompilerPlatform(15), ShaderQuality(3), ShaderRequirements(23), ShaderSnippetData(4), ShaderType(8), TierSettings(12)
- `UnityEditor.SceneManagement`: AddedComponent(4), AddedGameObject(5), EditorSceneManager(31), MainStage, NewSceneMode(2), NewSceneSetup(2), ObjectOverride(5), OpenSceneMode(3), PrefabOverride(4), PrefabStage(8), PrefabStageUtility(3), PreviewSceneStage(4), RemovedComponent(5), RemovedGameObject(5), SceneCullingMasks(3), SceneSetup(3), Stage(13), StageHandle(4), StageUtility(12)
- `UnityEditor.SceneManagement.EditorSceneManager`: NewSceneCreatedCallback, SceneClosedCallback, SceneClosingCallback, SceneDirtiedCallback, SceneManagerSetupRestoredCallback, SceneOpenedCallback, SceneOpeningCallback, SceneSavedCallback, SceneSavingCallback
- `UnityEditor.SceneManagement.PrefabStage`: Mode(2)
- `UnityEditor.SceneTemplate`: DependencyInfo(2), ISceneTemplatePipeline(3), InstantiationResult(2), SceneTemplateAsset(9), SceneTemplatePipelineAdapter(3), SceneTemplateService(3), TemplateInstantiationMode(2)
- `UnityEditor.SceneTemplate.SceneTemplateService`: NewTemplateInstantiated, NewTemplateInstantiating
- `UnityEditor.SceneView`: AdditionalSettings_2(3), CameraMode(5), CameraSettings(14), IAdditionalSettings(3), SceneViewState(21)
- `UnityEditor.Scripting`: ManagedDebugger(3)
- `UnityEditor.Search`: AssetIndexChangeSet(4), CustomObjectIndexerAttribute(2), CustomObjectIndexerTarget(5), Dispatcher(3), DisplayMode(5), FetchPreviewOptions(5), FuzzySearch(1), IFilterNode(5), INestedQueryNode(1), IPropertyDatabaseRecord(3), IPropertyDatabaseRecordValue(1), IPropertyDatabaseView(12), IQueryEngineFilter(19), IQueryHandlerFactory_3(1), IQueryHandler_2(1), IQueryNode(8), IQuerySource(4), ISearchDatabase(5), ISearchList(7), ISearchNode(2), ISearchQuery(15), ISearchView(27), ITableView(17), IndexingOptions(8), ItemSelectors(3), ObjectField(7), ObjectIndexer(5), ParsedQuery_2(9), PropertyDatabase(17), PropertyDatabaseRecordKey(6), PropertyDatabaseType(20), PropertyTable(3), QueryBlock(7), QueryEngine, QueryEngineFilterAttribute(7), QueryEngineParameterTransformerAttribute, QueryError(3), QueryFilterOperator(3), QueryGraph(3), QueryGraphOptimizationOptions(3), QueryListBlock(5), QueryListBlockAttribute(6), QueryNodeType(14), QueryToken(3), QueryValidationOptions(3), RefreshFlags(8), SearchAction(7), SearchActionsProviderAttribute, SearchColumn(15), SearchColumnCompareArgs(3), SearchColumnEventArgs(8), SearchColumnFlags(10), SearchColumnProviderAttribute(1), SearchContext(21), SearchDocument(8), SearchDocumentFlags(6), SearchExpression(20), SearchExpressionContext(14), SearchExpressionEvaluationHints(8), SearchExpressionEvaluatorAttribute, SearchExpressionEvaluatorSignatureOverloadAttribute, SearchExpressionKeyword(7), SearchExpressionRuntime(7), SearchExpressionType(17), SearchField(4), SearchFlags(25), SearchIndexer(28), SearchItem(30), SearchItemOptions(9), SearchItemProviderAttribute, SearchMonitor(5), SearchMonitorView(6), SearchProposition(1), SearchPropositionFlags(6), SearchPropositionFlagsExtensions(2), SearchPropositionOptions(1), SearchProvider(24), SearchQueryError(6), SearchQueryErrorType(2), SearchResult(8), SearchSelection(7), SearchSelectorArgs(1), SearchSelectorAttribute(1), SearchService(18), SearchSettings(3), SearchTable(8), SearchUtils(35), SearchValue(8), SearchViewState(30), ShowDetailsOptions(9), StringView(19), TextCursorPlacement(9)
- `UnityEditor.Search.Providers`: SceneQueryEngineFilterAttribute, SceneQueryEngineParameterTransformerAttribute
- `UnityEditor.Search.SearchValue`: ValueType(11)
- `UnityEditor.SearchService`: AdvancedObjectSelectorAttribute, AdvancedObjectSelectorEventType(4), AdvancedObjectSelectorParameters(4), AdvancedObjectSelectorValidatorAttribute, ISearchContext(4), ISearchEngineBase(5), ISelectorEngine(2), ObjectSelector(3), ObjectSelectorEngineAttribute, ObjectSelectorHandlerAttribute(1), ObjectSelectorSearch(3), ObjectSelectorSearchContext(12), ObjectSelectorSearchEndSessionModes(2), ObjectSelectorTargetInfo(4), Project(3), ProjectSearch(3), ProjectSearchContext(4), ProjectSearchEngineAttribute, SceneSearch(3), SceneSearchContext(6), SceneSearchEngineAttribute, SearchEngineScope(3), VisibleObjects(4)
- `UnityEditor.ShaderApiReflection`: ErrorCode(13), LogMessage(4), ReflectedFunction(10), ReflectedParameter(5), ShaderIncludeReflection(2), SourceLocation(2)
- `UnityEditor.ShaderApiReflection.LogMessage`: Severity(2)
- `UnityEditor.ShaderApiReflection.ReflectedParameter`: Direction(3)
- `UnityEditor.ShaderData`: ConstantBufferInfo(3), ConstantInfo(9), Pass(7), PreprocessedVariant(3), ResourceBindingInfo(5), ResourceKind(7), Subshader(4), TextureBindingInfo(6), VariantCompileInfo(7)
- `UnityEditor.ShaderKeywordFilter`: ApplyRulesIfGraphicsAPIAttribute, ApplyRulesIfNotGraphicsAPIAttribute, ApplyRulesIfTagsEqualAttribute, ApplyRulesIfTagsNotEqualAttribute, FilterAction(3), FilterAttribute, GraphicsAPIConstraintAttribute, RemoveIfAttribute, RemoveIfNotAttribute, RemoveOrSelectAttribute, SelectIfAttribute, SelectIfNotAttribute, SelectOrRemoveAttribute, TagConstraintAttribute
- `UnityEditor.ShaderKeywordFilter.FilterAttribute`: EvaluationMode(2), Precedence(2)
- `UnityEditor.ShaderUtil`: ShaderPropertyType(6)
- `UnityEditor.Shaders`: ShaderBuildSettings(6)
- `UnityEditor.Shaders.ShaderBuildSettings`: KeywordDeclarationOverride(3), KeywordOverrideInfo(3), ShaderVariantGenerationMode(4)
- `UnityEditor.ShortcutManagement`: ActiveProfileChangedEventArgs(2), ClutchShortcutAttribute, IShortcutContext(1), IShortcutManager(12), KeyCombination(7), ReserveModifiersAttribute(1), ShortcutArguments(2), ShortcutBaseAttribute, ShortcutBinding(5), ShortcutBindingChangedEventArgs(3), ShortcutManager(6), ShortcutModifiers(5), ShortcutStage(2)
- `UnityEditor.SpeedTree.Importer`: DiffuseProfileCallbackAttribute(1), MaterialSettingsCallbackAttribute(1), SpeedTree9Importer
- `UnityEditor.SpeedTree.Importer.SpeedTree9Importer`: OnAssetPostProcess, OnCustomEditorSettings
- `UnityEditor.SpeedTreeImporter`: MaterialLocation(2)
- `UnityEditor.Sprites`: SpriteUtility(4)
- `UnityEditor.TerrainTools`: BrushGUIEditFlags(7), BrushesOverlay(2), DetailBrushBounds(4), DetailBrushRepresentation(2), FoliageIndex(2), IOnInspectorGUI(2), IOnPaint(8), IOnSceneGUI(8), MaterialIndex(1), NeighborTerrainsIndex(1), OnInspectorGUIContext(2), PaintDetailsToolUtility(7), PaintTreesDetailsContext(3), RepaintFlags(2), SculptIndex(5), TerrainBrushPreviewMode(2), TerrainCategory(5), TerrainInspectorUtility(1), TerrainPaintToolWithOverlaysBase(22), TerrainPaintUtilityEditor(4), TerrainToolShortcutContext(2)
- `UnityEditor.Toolbars`: EditorToolbarButton(2), EditorToolbarDropdown, EditorToolbarDropdownToggle(5), EditorToolbarElementAttribute(2), EditorToolbarFloatField, EditorToolbarSlider(4), EditorToolbarToggle(7), EditorToolbarUtility(1), IAccessContainerWindow(1), IOverrideToolbar(1), MainToolbar(1), MainToolbarButton, MainToolbarContent(3), MainToolbarDockPosition(3), MainToolbarDropdown, MainToolbarElement(4), MainToolbarElementAttribute(5), MainToolbarLabel, MainToolbarSlider, MainToolbarToggle, OverridableToolbar(2)
- `UnityEditor.TypeCache`: FieldInfoCollection(9), MethodCollection(9), TypeCollection(9)
- `UnityEditor.TypeCache.FieldInfoCollection`: Enumerator(3)
- `UnityEditor.TypeCache.MethodCollection`: Enumerator(3)
- `UnityEditor.TypeCache.TypeCollection`: Enumerator(3)
- `UnityEditor.U2D`: ScriptablePacker(3), SpriteAtlasAsset(18), SpriteAtlasExtensions(15), SpriteAtlasImporter(6), SpriteAtlasPackingSettings(5), SpriteAtlasTextureSettings(6), SpriteAtlasUtility(3), SpriteEditorExtension(2)
- `UnityEditor.U2D.ScriptablePacker`: PackTransform(4), PackerData(5), SpriteData(8), SpritePack(4), TextureData(3)
- `UnityEditor.UIElements`: AssetMonitoringUtilities(2), BindingExtensions(6), CurveField(7), EnumFlagsField(4), GradientField(9), IToolbarMenuElement(1), IUxmlUpgrader(3), InspectorElement(13), LayerField(5), LayerMaskField(5), ObjectField(8), PropertyField(8), RenderingLayerMaskField(4), SearchFieldBase_2(13), SerializedObjectChangeEvent(3), SerializedPropertyChangeEvent(3), TagField(5), Toolbar(1), ToolbarBreadcrumbs(5), ToolbarButton(1), ToolbarMenu(6), ToolbarMenuElementExtensions(1), ToolbarPopupSearchField(1), ToolbarSearchField(9), ToolbarSpacer(4), ToolbarToggle(1), UxmlNamespacePrefixAttribute(2), UxmlSerializedDataCreator(1), UxmlUpgradeService(5), VisualElementReferenceField(6)
- `UnityEditor.UIElements.CurveField`: RenderMode(3)
- `UnityEditor.UIElements.ToolbarMenu`: Variant(2)
- `UnityEditor.Undo`: PostprocessModifications, UndoRedoCallback, UndoRedoEventCallback, WillFlushUndoRecord
- `UnityEditor.UnityLinker`: UnityLinkerBuildPipelineData(2)
- `UnityEditor.VersionControl`: Asset(15), AssetList(3), ChangeSet(3), ChangeSets, CheckoutMode(4), CompletionAction(8), ConfigField(5), FileMode(3), IIconOverlayExtension(1), IInspectorWindowExtension(2), IPopupMenuExtension(1), ISettingsInspectorExtension(1), IconOverlayType(3), MergeMethod(3), Message(3), OnlineState(3), Plugin(2), Provider(48), ResolveMethod(3), RevertMode(3), SubmitResult(4), Task(11), VersionControlAttribute(2), VersionControlDescriptor(2), VersionControlManager(3), VersionControlObject(5), VersionControlUtils(1)
- `UnityEditor.VersionControl.Asset`: States(21)
- `UnityEditor.VersionControl.Message`: Severity(4)
- `UnityEditor.VersionControl.Provider`: PreCheckoutCallback, PreSubmitCallback
- `UnityEngine.LightTransport`: InputExtraction(4), IntegrationContext(1), ProbeBakeRequest(14), ProbeBakeRequestOutput(5), RadeonRaysContext(11), RadeonRaysProbeIntegrator(7), RadeonRaysWorld(3)
- `UnityEngine.LightTransport.InputExtraction`: BakeInput(5)
- `UnityEngine.LightTransport.PostProcessing`: RadeonRaysProbePostProcessor(8), ReferenceProbePostProcessor(8)
- `UnityEngine.UIElements`: EditorTextRenderingMode(2)
