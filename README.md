# Agent Limit Monitor

<img src="assets/app-icon.svg" width="72" alt="Agent Limit Monitor">

Компактный виджет на панели задач Windows. Показывает оставшиеся лимиты ChatGPT (Codex), Claude Code, Antigravity и GitHub Copilot, кредиты Z.AI AutoClaw и баланс DeepSeek и OpenRouter. Нужные провайдеры выбираются в меню настроек.

![Виджет на панели задач: лимит ChatGPT и балансы DeepSeek и OpenRouter](docs/screenshot-widget.png)

При наведении курсора открываются подробности по включённым провайдерам: тариф, окна лимитов, время сброса, кредиты и баланс — в зависимости от доступных данных.

![Подсказка с окнами лимитов ChatGPT и балансами DeepSeek и OpenRouter](docs/screenshot-tooltip.png)

## Возможности

- Выбор провайдеров и частоты обновления через правый клик по виджету или значку в области уведомлений.
- Перетаскивание виджета вдоль панели задач, выбор монитора и сохранение позиции между запусками.
- Автоматическая светлая или тёмная тема Windows, масштабирование под DPI и интерфейс на шести языках, включая русский.
- Запуск без установки, автозапуск с Windows и обновление приложения через GitHub Releases.

## Что показывает

| Провайдер | Что показывает | Подключение |
|---|---|---|
| ChatGPT (Codex) | Оставшийся процент и время сброса лимита | Сохранённый вход в Codex |
| Z.AI AutoClaw | Кредиты и срок их действия | Сохранённый вход в AutoClaw |
| DeepSeek | Баланс счёта | Вход в DeepSeek Harness или API-ключ |
| OpenRouter | Баланс счёта в USD | Вход во встроенном браузере или Management key |
| Claude Code | Квоты за 5 часов и 7 дней | Сохранённый вход в Claude Code |
| Antigravity | Квоты Gemini | Учётные данные в Windows Credential Manager |
| GitHub Copilot | Квоты premium, chat и completions | Вход в GitHub CLI или токен из переменной окружения |

Тариф ChatGPT определяется автоматически по ответу сервиса. Если у аккаунта несколько окон лимитов, в строке виджета приоритет получает окно с остатком 0%. Если исчерпано несколько окон, показывается самый поздний сброс. В остальных случаях по умолчанию выбирается самое ограниченное окно. Все доступные окна, их проценты и время сброса видны в подсказке.

## Размер

- exe: **около 1 МБ**
- потребление памяти зависит от включённых провайдеров; браузерный режим OpenRouter дополнительно запускает процессы WebView2
- обычная высота виджета при масштабе 100% — 42 px; при большом числе провайдеров она увеличивается. Ширина зависит от значений, при четырёх и более провайдерах используются две колонки
- шрифт Segoe UI Variable Text 11 px; для 中文 — Microsoft YaHei UI, для हिन्दी — Nirmala UI
- нативный Win32-интерфейс и один фоновый поток опроса; WebView2 используется только в браузерном режиме OpenRouter

## Скачать

Скачайте [agent-limit-monitor.exe](https://github.com/sstpnk/agent-limit-monitor/releases/latest/download/agent-limit-monitor.exe) из последнего релиза и запустите его. Установка не требуется. Описание изменений — в [GitHub Releases](https://github.com/sstpnk/agent-limit-monitor/releases/latest).

## Запуск

```powershell
.\agent-limit-monitor.exe
```

Полезные флаги:

```powershell
.\agent-limit-monitor.exe --diagnose           # лог рядом с exe или в %LOCALAPPDATA%\AgentLimitMonitor
.\agent-limit-monitor.exe --config C:\path\config.json
```

- Левый клик по значку в области уведомлений — показать или скрыть виджет.
- Правый клик по виджету или значку — **Обновить значения**, **Настройки** (Частота обновления, Провайдеры, Монитор, Автозапуск с системой, Язык приложения), **Сбросить позицию**, **Обновить приложение**, **Выход**.
- Виджет расположен на панели задач слева от области уведомлений. Перетащите его левой кнопкой мыши, чтобы изменить положение; позиция сохраняется. Открытие меню «Пуск» не переключает виджет в плавающий режим.
- **Настройки → Монитор** появляется при нескольких активных экранах в режиме расширения рабочего стола. По умолчанию выбран **Монитор 1**. Выбор сохраняется по идентификатору экрана; при выборе другого монитора смещение сбрасывается. В режиме дублирования отдельного выбора нет.
- При отключении выбранного экрана виджет временно переходит на Монитор 1 (если он недоступен — на основной доступный экран). После подключения возвращается на выбранный экран. **Сбросить позицию** закрепляет виджет на доступном экране и обнуляет смещение, поэтому после сброса он уже не вернётся на отключённый монитор.
- Если на выбранном экране нет панели задач, виджет располагается внизу его рабочей области. Изменения экранов и панелей проверяются каждые 2 секунды и при уведомлении Windows об изменении дисплеев.
- **Обновить приложение** проверяет GitHub Releases, скачивает exe, заменяет текущий и перезапускает приложение.
- **Автозапуск с системой** добавляет/удаляет значение `AgentLimitMonitor` в `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`.
- **Язык приложения** — системный или один из: English, 简体中文, Español, हिन्दी, Français, Русский; выбор сохраняется в конфиг.

## Конфигурация

Файл: `%APPDATA%\AgentLimitMonitor\config.json`. Если рядом с exe лежит `config.json`, используется он (portable-режим). Пример — [config.example.json](config.example.json).

```json
{
  "language": "system",
  "poll_interval_secs": 120,
  "display": { "labels": "full", "dock": "taskbar", "compact": false },
  "position": { "monitor_id": "", "taskbar_index": 0, "offset": 0 }
}
```

Полный пример со всеми провайдерами — в [config.example.json](config.example.json).

Основные поля:

- `position.monitor_id` — идентификатор выбранного монитора, записывается через меню; пустой — Монитор 1. `taskbar_index` оставлен для совместимости со старой конфигурацией;
- `language` — `system` или `en`, `zh`, `es`, `hi`, `fr`, `ru`;
- `providers.chatgpt.enabled` — показывать ChatGPT;
- `providers.zai.refresh_token` — `false` по умолчанию; `true` разрешает приложению обновлять OAuth-токен AutoClaw и хранить его в DPAPI-файле `%APPDATA%\AgentLimitMonitor\zai-token.bin`;
- `providers.deepseek.api_key_env` — имя переменной окружения (по умолчанию `DEEPSEEK_API_KEY`); ключ в конфиг не записывается;
- `providers.deepseek.use_platform_token` — читать баланс через DeepSeek Harness (`~/.dsh/.credentials.yaml`), по умолчанию `true`;
- `providers.openrouter.enabled` — включить OpenRouter; по умолчанию откроется обычное окно входа;
- `providers.openrouter.use_api_key` — использовать сохранённый в Windows Credential Manager ключ вместо браузера; наведите курсор на **Настройки → Провайдеры → OpenRouter**, затем выберите **Подключить ключ**;
- `providers.claude.enabled` / `auth_path` — Claude Code; путь пустой = `~/.claude/.credentials.json`;
- `providers.antigravity.enabled` — Antigravity (Windows Credential Manager `gemini:antigravity`);
- `providers.copilot.enabled` — GitHub Copilot (`COPILOT_GITHUB_TOKEN`, `GH_TOKEN`, `GITHUB_TOKEN` или `gh auth token`);
- `poll_interval_secs` — 30–3600 секунд;
- `display.labels` — `full` или `short`;
- `display.dock` — `taskbar` или `floating`;
- `display.compact` — уменьшенная высота/шрифт для низкого taskbar.

### DeepSeek

Основной источник — DeepSeek Harness: приложение читает токен `deepseek-account-platform/default` из `~/.dsh/.credentials.yaml` и запрашивает `platform.deepseek.com/api/v0/users/get_user_summary` с заголовком `x-dsh-auth-token`. Это те же данные, что показывает `platform.deepseek.com/usage`; ключ в `config.json` не хранится. Если Harness не установлен, используется `DEEPSEEK_API_KEY` и официальный `api.deepseek.com/user/balance`.

Показываются только ненулевые компоненты; `Итого` выводится лишь когда компонентов два. Если кошелёк один, показывается одна строка — `Баланс` со сроком, без дублирующего `Итого`.

### OpenRouter

Включите OpenRouter кликом по строке **Настройки → Провайдеры → OpenRouter**. Чтобы выбрать способ подключения, задержите курсор на этой строке: откроется подменю входа через браузер и подключения ключа. При первом включении без сохранённого ключа приложение открывает отдельное окно, в котором войдите в OpenRouter как обычно. После успешного входа окно скрывается, а виджет обновляет страницу Credits в фоне и показывает баланс в USD. Профиль входа хранится локально рядом с `config.json` в каталоге `openrouter-webview` (по умолчанию `%APPDATA%\AgentLimitMonitor\openrouter-webview`); кэш `openrouter.json` содержит только баланс и время обновления.

Если сессия истекла, окно появится снова. Для работы нужен установленный Microsoft Edge WebView2 Runtime, который обычно уже есть в Windows 10/11. Страница обновляется раз в минуту; данные старше 15 минут отмечаются как устаревшие. Если закрыли окно до входа, выключите и снова включите провайдер, чтобы открыть его заново.

Если OpenRouter блокирует встроенный браузер через Cloudflare, виджет показывает причину. В подменю OpenRouter можно выбрать **Подключить ключ**. Для баланса счёта OpenRouter требует [Management key](https://openrouter.ai/docs/api/api-reference/credits/get-remaining-credits); обычный ключ API не имеет доступа к этому показателю. Ключ вводится в приложении и хранится в Windows Credential Manager под именем `AgentLimitMonitor/OpenRouter`, в JSON-конфиг и диагностический лог он не попадает. Ссылка в окне ввода открывает управление ключами в браузере. В этом же подменю можно удалить ключ или вернуться к входу через браузер.

**Обновить значения** запрашивает новые данные, сохраняя выбор провайдеров и способ подключения. Ошибка сети или авторизации не отключает OpenRouter и не удаляет ключ. Изменения `config.json`, внесённые вручную, применяются при следующем запуске приложения.

### Claude Code

Читается OAuth-токен из `~/.claude/.credentials.json` (или `CLAUDE_CONFIG_DIR`/`auth_path`), запрашивается `api.anthropic.com/api/oauth/usage`. Показываются окна `5ч` и `7д`; в строке — самое ограниченное. Если токен истёк — запустите `claude`, приложение подхватит новый файл.

### Antigravity

Токен лежит в Windows Credential Manager под target `gemini:antigravity`; приложение запрашивает Cloud Code API (`loadCodeAssist` + `retrieveUserQuotaSummary`). Показываются квоты Gemini; другие модели — в подсказке.

### GitHub Copilot

Токен ищется в `COPILOT_GITHUB_TOKEN`, `GH_TOKEN`, `GITHUB_TOKEN`, затем через `gh auth token`/`hosts.yml`. Запрашивается `api.github.com/copilot_internal/user`, показываются premium/chat/completions квоты. Для бесплатного тарифа используется `limited_user_quotas`.

### Z.AI AutoClaw

Приложение читает зашифрованный `account-credentials.enc` из `%APPDATA%\AutoClaw-oversea-official` (DPAPI + AES-256-GCM), запрашивает wallet и ledger. Файлы AutoClaw не изменяются.

Токен доступа AutoClaw живёт около 24 часов. По умолчанию приложение **не обновляет** его: если токен истёк — `Z.AI —`, откройте AutoClaw, и виджет подхватит новый токен при следующем опросе. Опция `refresh_token: true` включает самостоятельное обновление; новый токен хранится только в DPAPI-файле приложения.

Внутренний API Z.AI недокументирован и может измениться — это главный риск. Если положительный кошелёк один, в подсказке показывается только он и срок действия, без `Итого`.

### ChatGPT

Используется OAuth-токен Codex. Если прямой запрос не проходит из-за ошибки авторизации или блокировки Cloudflare, приложение повторяет его через установленный Node.js. Если этот способ тоже недоступен, строка показывает `—`. Node.js ищется в стандартных каталогах установки и в `PATH`.

Токен Codex не обновляется этим приложением. Если он истёк — запустите `codex login` (или воспользуйтесь Codex CLI), после чего нажмите «Обновить».

### API-ключ ChatGPT

Если в `auth.json` нет OAuth-токенов, а только `OPENAI_API_KEY`, провайдер ChatGPT показывает `—`: он читает лимиты аккаунта Codex и не поддерживает баланс OpenAI API.

### Языки

Меню и подписи виджета доступны на шести языках: English, 简体中文, Español, हिन्दी, Français и Русский. «Системный по умолчанию» выбирает язык Windows. Выбор хранится в `language` и применяется сразу, без перезапуска.

### Автозапуск

Пункт **Автозапуск с системой** работает через `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`; путь всегда указывает на текущий exe. Включение или выключение не требует прав администратора.

## Сборка

Нужны Rust (MSVC) и Visual Studio Build Tools с C++:

```bat
build.bat build --release
```

`build.bat` сам находит Build Tools и добавляет cargo в PATH. Результат:

```text
target\release\agent-limit-monitor.exe
```

Проверка:

```powershell
.\target\release\agent-limit-monitor.exe --diagnose
```

## Ограничения

- Настройки доступны через контекстное меню; история и графики не ведутся.
- Z.AI использует внутренний API и зашифрованный файл AutoClaw; при изменении формата провайдер мягко отключится (`Z.AI —`).
- ChatGPT зависит от Cloudflare; fallback требует Node.js.
- Для Claude Code, Antigravity и Copilot нужен вход в соответствующий инструмент. Если учётные данные недоступны, строка включённого провайдера показывает `—`.
- Обновление запускается пунктом **Обновить приложение** в меню и использует файл `agent-limit-monitor.exe` из последнего GitHub Release.
- После перезапуска `explorer.exe` виджет заново находит панель задач; сохранённая привязка к монитору сохраняется.

## Лицензия

MIT. Форк основан на [Claude Code Usage Monitor](https://github.com/sstpnk/Claude-Code-Usage-Monitor).

