@@ ZEngine.BoxGroupAttribute
summary: Группирует поля в Inspector внутри рамки с необязательным заголовком.

@@ ZEngine.ButtonAttribute
summary: Отображает метод компонента или `ScriptableObject` как кнопку в Inspector.

@@ ZEngine.ButtonSizes
summary: Предустановленные размеры кнопок, создаваемых атрибутом `ButtonAttribute` в Inspector.

@@ ZEngine.ColorUsageAttribute
summary: Настраивает отображение поля `Color` в Inspector: показ альфа-канала и режим HDR.

@@ ZEngine.CreateAssetMenuAttribute
summary: Добавляет тип `ScriptableObject` в меню создания ассетов редактора (**Assets → Create**).

@@ ZEngine.DisableIfAttribute
summary: Делает поле недоступным для редактирования в Inspector при выполнении указанного условия (имя поля, свойства или метода).

@@ ZEngine.DisableInEditorModeAttribute
summary: Делает поле доступным только для чтения в режиме редактирования (вне Play Mode).

@@ ZEngine.DisableInPlayModeAttribute
summary: Делает поле доступным только для чтения во время Play Mode.

@@ ZEngine.DisplayAsStringAttribute
summary: Отображает значение поля в Inspector в виде нередактируемого текста.

@@ ZEngine.EnableIfAttribute
summary: Включает редактирование поля в Inspector только при выполнении указанного условия.

@@ ZEngine.EnumToggleButtonsAttribute
summary: Отображает поле перечисления в Inspector в виде ряда кнопок-переключателей вместо выпадающего списка.

@@ ZEngine.FoldoutGroupAttribute
summary: Объединяет поля в Inspector в сворачиваемую секцию (foldout) с заголовком.

@@ ZEngine.GUIColorAttribute
summary: Задаёт оттенок (цвет) элемента управления поля в Inspector.

@@ ZEngine.HideIfAttribute
summary: Скрывает поле в Inspector при выполнении указанного условия.

@@ ZEngine.HideInEditorModeAttribute
summary: Скрывает поле в Inspector в режиме редактирования (показывает только в Play Mode).

@@ ZEngine.HideInPlayModeAttribute
summary: Скрывает поле в Inspector во время Play Mode.

@@ ZEngine.HideLabelAttribute
summary: Скрывает подпись (имя) поля в Inspector, отдавая всю ширину элементу управления.

@@ ZEngine.HorizontalGroupAttribute
summary: Располагает несколько полей в Inspector в одну горизонтальную строку.

@@ ZEngine.IndentAttribute
summary: Сдвигает поле в Inspector на заданный уровень отступа.

@@ ZEngine.InfoBoxAttribute
summary: Выводит над полем в Inspector информационное, предупреждающее или ошибочное сообщение (возможно условно).

@@ ZEngine.InfoMessageType
summary: Тип и иконка сообщения для `InfoBoxAttribute` (`None`, `Info`, `Warning`, `Error`).

@@ ZEngine.InlineButtonAttribute
summary: Добавляет кнопку вызова метода прямо справа от поля в Inspector.

@@ ZEngine.InspectorConditionAttribute
summary: Базовый класс атрибутов условного отображения и доступности полей в Inspector (`ShowIf`, `HideIf`, `EnableIf`, `DisableIf`).

@@ ZEngine.IValueDropdownItem
summary: Интерфейс элемента выпадающего списка для `ValueDropdownAttribute` (подпись и значение).

@@ ZEngine.LabelTextAttribute
summary: Заменяет отображаемую подпись поля в Inspector на указанную строку.

@@ ZEngine.LabelWidthAttribute
summary: Задаёт ширину колонки подписи для поля в Inspector в пикселях.

@@ ZEngine.ListDrawerSettingsAttribute
summary: Настраивает отображение списков и массивов в Inspector (сворачивание, добавление/удаление, нумерация, пагинация).

@@ ZEngine.MaxValueAttribute
summary: Ограничивает редактируемое числовое поле в Inspector сверху заданным максимальным значением.

@@ ZEngine.MinMaxSliderAttribute
summary: Отображает поле `float2` в Inspector как ползунок выбора диапазона `[min, max]`.

@@ ZEngine.MinValueAttribute
summary: Ограничивает редактируемое числовое поле в Inspector снизу заданным минимальным значением.

@@ ZEngine.OnValueChangedAttribute
summary: Вызывает указанный метод объекта при изменении значения поля в Inspector.

@@ ZEngine.ProgressBarAttribute
summary: Отображает числовое поле в Inspector в виде индикатора прогресса в заданном диапазоне.

@@ ZEngine.PropertyGroupAttribute
summary: Базовый класс атрибутов группировки полей в Inspector (`BoxGroup`, `FoldoutGroup`, `HorizontalGroup`, `TabGroup`).

@@ ZEngine.PropertyOrderAttribute
summary: Задаёт порядок отображения поля или кнопки в Inspector (меньшие значения выводятся выше).

@@ ZEngine.PropertyRangeAttribute
summary: Отображает числовое поле в Inspector в виде ползунка с фиксированными или динамическими границами.

@@ ZEngine.PropertySpaceAttribute
summary: Добавляет вертикальный отступ перед и/или после поля в Inspector.

@@ ZEngine.ReadOnlyAttribute
summary: Делает поле доступным только для просмотра в Inspector.

@@ ZEngine.RequiredAttribute
summary: Показывает предупреждение или ошибку в Inspector, если ссылочное или строковое поле не заполнено.

@@ ZEngine.ShowIfAttribute
summary: Показывает поле в Inspector только при выполнении указанного условия.

@@ ZEngine.ShowInInspectorAttribute
summary: Отображает в Inspector несериализуемое поле или свойство (в том числе только для чтения).

@@ ZEngine.SuffixLabelAttribute
summary: Добавляет поясняющую подпись справа от поля ввода в Inspector (например, единицы измерения).

@@ ZEngine.TabGroupAttribute
summary: Размещает поля в Inspector на вкладках с заданными названиями.

@@ ZEngine.TableListAttribute
summary: Отображает список структур или классов в Inspector в виде таблицы со столбцами по полям.

@@ ZEngine.TitleAttribute
summary: Выводит оформленный заголовок (и необязательный подзаголовок с разделителем) над полем в Inspector.

@@ ZEngine.ValidateInputAttribute
summary: Проверяет значение поля в Inspector с помощью указанного метода-валидатора и выводит сообщение при ошибке.

@@ ZEngine.ValueDropdownAttribute
summary: Заменяет стандартное поле ввода в Inspector выпадающим списком допустимых значений из метода, свойства или поля.

@@ ZEngine.ValueDropdownItem<T>
summary: Элемент выпадающего списка `ValueDropdownAttribute` с отображаемым текстом и типизированным значением `T`.

@@ ZEngine.ValueDropdownList<T>
summary: Типизированный список пар «подпись — значение» для удобного возврата из источника `ValueDropdownAttribute`.

@@ ZEngine.Serialization.FormerlySerializedAsAttribute
summary: Сохраняет данные сериализуемого поля при его переименовании, указывая прежнее имя в JSON сцены или префаба.
