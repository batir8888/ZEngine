# Сторонние компоненты

Основные зависимости (полный список крейтов и их лицензий: `cargo metadata` / `cargo tree` в `rust/`).

| Компонент | Лицензия | Назначение |
|---|---|---|
| wgpu, naga | MIT / Apache-2.0 | рендеринг (Direct3D 12 / Vulkan / Metal), перевод шейдеров |
| AMD FidelityFX FSR 3.1.6 ([FidelityFX SDK v2.4.0](https://github.com/GPUOpen-LibrariesAndSDKs/FidelityFX-SDK/tree/v2.4.0/Kits/FidelityFX/upscalers/fsr3)) | MIT, уведомления AMD включены в исходники | шейдеры временного апскейла в `zengine-render/shaders/fsr3`, с адаптацией ресурсов и редукций для WebGPU |
| DirectX Shader Compiler (поставляется в `dxc/`) | LLVM (University of Illinois/NCSA), MIT, Microsoft — тексты лицензий в `dxc/` | компиляция HLSL в SPIR-V |
| winit | Apache-2.0 | окна и ввод |
| gilrs | MIT / Apache-2.0 | геймпады |
| arboard | MIT / Apache-2.0 | буфер обмена |
| rfd | MIT | системные диалоги выбора файлов и окна сообщений |
| windows, windows-sys | MIT / Apache-2.0 | Win32 и COM (автоматизация Visual Studio, рамка окна редактора) |
| Rapier (rapier3d, rapier2d) | Apache-2.0 | физика |
| cpal | Apache-2.0 | вывод звука |
| symphonia | MPL-2.0 | декодирование WAV / OGG Vorbis / MP3 (используется без изменений) |
| opus-decoder | MIT / Apache-2.0 | декодирование Ogg Opus |
| ufbx (Samuli Raivio) | MIT / Unlicense | импорт FBX (C-библиотека через биндинги `ufbx`) |
| ab_glyph | Apache-2.0 | растеризация шрифтов |
| Yoga 3.2 (Meta) | MIT | алгоритм flex-раскладки UI Toolkit, перенесён в `zengine-ui` |
| image, texpresso | MIT / Apache-2.0, MIT | загрузка изображений, сжатие BC1/BC3 |
| Basis Universal 2.5 (Binomial; в `rust/crates/zengine-basisu`) | Apache-2.0; в кодировщике редактора также tinyexr (BSD-3-Clause), qoi и tinydds (MIT), jpgd (public domain) | текстуры веб-сборок: кодирование ETC1S/KTX2 в редакторе, перекодирование в BC/ETC2/ASTC в плеере |
| serde, serde_json, chrono, rand, bytemuck, libloading | MIT / Apache-2.0 / Zlib / ISC | общие библиотеки |
| schemars | MIT | генерация JSON Schema рецептов `zengine-model` |
| notify | CC0-1.0 | слежение за файлами |
| ureq (rustls, webpki-roots) | MIT / Apache-2.0 (корневые сертификаты: CDLA-Permissive-2.0) | HTTP (пакеты, `ZEngine.Networking`) |
| zip, tar, flate2 | MIT / Apache-2.0 | архивы пакетов |
| Roboto Medium (`assets/fonts`) | Apache-2.0 | шрифт интерфейса игры по умолчанию |
| Roslyn (Microsoft.CodeAnalysis.CSharp) | MIT | компиляция C# в редакторе |
| .NET runtime / SDK | MIT | управляемая среда исполнения |

Исходный код проекта не содержит и не использует код, ресурсы или названия продукта, с которого составлялось
ТЗ; реализация выполнена по функциональному описанию (см. `docs/TZ.md`, раздел 13).
