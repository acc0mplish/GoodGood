# История изменений

[한국어](ko-KR.md) · [English](en-US.md) · [Español](es-ES.md) · [Deutsch](de-DE.md) · [日本語](ja-JP.md) · [Français](fr-FR.md) · **Русский**

Изменения в каждой версии GoodGood, заметные пользователям. Номера версий следуют формату 2026.11.0: год, месяц и порядковый номер выпуска в этом месяце. Этот файл переведён из [истории изменений на корейском](ko-KR.md) и соответствует ей пункт за пунктом.

## [2026.12.0](https://github.com/acc0mplish/GoodGood/compare/v2026.11.0...v2026.12.0) - 2026-12-27

### Несовместимые изменения

- **Привилегированная служба**: Протокол службы изменился. Пока служба не обновлена в настройках, правила выполняются с правами самого GoodGood. ([d06798c](https://github.com/acc0mplish/GoodGood/commit/d06798c7e9340aaaa52dae5ad6ba9bc650fbcfdb))

### Новые возможности

- **Страница «Журналы»**: Показывает журналы событий Windows в видах «Ключевые события», «С группировкой» и «Все события». Доступны фильтры по уровню, периоду, ID, источнику и тексту, а также выбор интервала на шкале времени. GoodGood только читает журналы. ([1d29137](https://github.com/acc0mplish/GoodGood/commit/1d29137cd36fb7dc4836eb566763fe1695a8bd84))
- **Пояснения к событиям**: Для выбранного события показываются сообщение, поля, XML и значение кодов ошибок. Учётные записи и адреса в журнале безопасности скрыты, пока их не решат показать. ([7bef317](https://github.com/acc0mplish/GoodGood/commit/7bef317ad4e9c129bac6690441c67df50901e4e0))
- **Новые события и файлы журналов**: Новые события показываются в реальном времени. Можно открыть сохранённые файлы `.evtx`, журналы установки Windows и текстовые журналы, а события сохранить в CSV или `.evtx`. ([ed9d3c4](https://github.com/acc0mplish/GoodGood/commit/ed9d3c4105090362e32d6af8f642ee958d9c4c43), [5d4bde9](https://github.com/acc0mplish/GoodGood/commit/5d4bde92914b37524bec01e69055e1cebce05986), [4676ea4](https://github.com/acc0mplish/GoodGood/commit/4676ea4b237667cd44f6ee037180dc578b252e54))
- **Показать связанные журналы**: Открывает связанные события прямо из службы, процесса или пункта аудита безопасности. ([1fe12d0](https://github.com/acc0mplish/GoodGood/commit/1fe12d02f6b92098476f37b2382db63dbcf6bfc0))
- **Страница «Аудит безопасности»**: Проверяет 64 пункта для серверов Windows или 18 пунктов для ПК по критериям KISA 2026. Параметры только читаются. Если нужны права администратора, GoodGood перезапускается и продолжает аудит. ([85fed03](https://github.com/acc0mplish/GoodGood/commit/85fed0353a346f44b412952b40d8ac1f5e2f4fc4), [637bdee](https://github.com/acc0mplish/GoodGood/commit/637bdee96849f083d22c15c4c3022911d9d512bd))
- **Сохранение подтверждений**: Сохраняет результаты: изображение для каждого пункта, окна параметров Windows, сводку связанных журналов, отчёты HTML и CSV и список SHA-256. На изображениях указаны имя компьютера и время в строке заголовка или водяном знаке. ([d365c81](https://github.com/acc0mplish/GoodGood/commit/d365c816d80580914cdbfaee6e19a9a8c5b21988), [a2102ce](https://github.com/acc0mplish/GoodGood/commit/a2102ce71ab9ad67a371e3daf4dc1c6b91ab13b2), [576f903](https://github.com/acc0mplish/GoodGood/commit/576f903a649fc6f74665983a0589ff027df34c09), [3e9c5ac](https://github.com/acc0mplish/GoodGood/commit/3e9c5ac2a0acd832bc1dc67d79b31b83e142a72d))
- **Вид «Трафик»**: На странице «Подключения» видны запросы и ответы HTTP, HTTPS и WebSocket, прошедшие через прокси GoodGood, с экспортом в HAR. В списке подключений появились фильтры и подробные сведения. ([0604501](https://github.com/acc0mplish/GoodGood/commit/06045010837245a366a17a47f397b9efc0580c5a))
- **Командная строка**: Команда `goodgood.exe --cli` на серверах без рабочего стола показывает сводку системы, процессы, службы, подключения, автозагрузку и аудит безопасности. ([0604501](https://github.com/acc0mplish/GoodGood/commit/06045010837245a366a17a47f397b9efc0580c5a))
- **Страница «Контейнеры»**: Показывает состояние контейнеров Docker и использование ресурсов только для чтения. Страница включается в настройках. ([66bf2ef](https://github.com/acc0mplish/GoodGood/commit/66bf2efc368f9bc844f51acc1bc24379a42127d9))
- **Проверить процесс**: Показывает потоки, дескрипторы, модули и память процесса. ([6d8153c](https://github.com/acc0mplish/GoodGood/commit/6d8153ced4b578fb49eaa684454e417f2875890b))
- **Правила для приложений**: Правила задают привязку к процессорам, резервирование ядер, схему питания и запрет сна. После закрытия приложения возвращается исходная схема питания. ([4805b5b](https://github.com/acc0mplish/GoodGood/commit/4805b5be46afbbf7e95ee88a68e1fbb10979fa2c), [b3fffe4](https://github.com/acc0mplish/GoodGood/commit/b3fffe41a5734dcf512f99e064d74f7b3e7a3889))
- **Предпросмотр и события правил**: Результат правила виден до применения, а журнал показывает, что было применено. Приложение можно выбрать из установленных программ, файлов или папок. ([681f50f](https://github.com/acc0mplish/GoodGood/commit/681f50f9fa61982a0b387c3306ba9aaa601a7373), [609987a](https://github.com/acc0mplish/GoodGood/commit/609987a6f3c27c6029aeea71c7324da97d15b0f6))
- **Условия поиска**: Списки процессов, служб, подключений и другие фильтруются по полю, единице размера и диапазону. Условия объединяются с помощью and, or и скобок. ([5ef1604](https://github.com/acc0mplish/GoodGood/commit/5ef16046ff5fdcf1eeead6d3d8b92e645fb87c6f), [3821627](https://github.com/acc0mplish/GoodGood/commit/3821627de61c511d0269a414a5210ba07c511266))
- **Копирование**: Меню «Другие действия» копирует видимый список как таблицу. Меню строк копируют имена, пути, командные строки и другие значения. ([a1c6d8f](https://github.com/acc0mplish/GoodGood/commit/a1c6d8f57b7e25fa453467af47c29e8e969fe77e), [c8d7b09](https://github.com/acc0mplish/GoodGood/commit/c8d7b0976be0996dfd9f992e77a0498aa36afd16))
- **Новый значок**: Значок и логотип приложения изменились. В области уведомлений по умолчанию используется новый логотип, а ранее выбранный стиль сохраняется. ([5bb5cda](https://github.com/acc0mplish/GoodGood/commit/5bb5cda81896a9d3c6250b11c831e51c645dbe1d), [78323f8](https://github.com/acc0mplish/GoodGood/commit/78323f8340f7a2a9e13691bcca4685be07960d41))
- **Страница настроек**: В широком окне карточки настроек расположены в два столбца. ([10da8ce](https://github.com/acc0mplish/GoodGood/commit/10da8ce5429b8bc1c3e2cd0e409a6e299746e749))

### Исправления

- **Сведения о диске**: Если система аварийно завершит работу во время чтения диска, автоматическое чтение прекратится со следующего запуска. Команда «Прочитать снова» читает диск ещё раз. ([1f3bb5a](https://github.com/acc0mplish/GoodGood/commit/1f3bb5a0360fc32c66899e04011e23786123c5d5))
- **Советы**: Свёрнутый блок советов больше не появляется после перезапуска. ([15d3c4a](https://github.com/acc0mplish/GoodGood/commit/15d3c4a841f55c7e2ed3e9bd23310793bc0ea8e1))

### Известные ограничения

- **Устранение уязвимостей**: Эта версия поддерживает только аудит и сохранение подтверждений. Функция, изменяющая параметры для устранения уязвимостей, не включена.
- **Windows Server**: Аудит безопасности и страница журналов проверены только в Windows 11. В Windows Server и в домене они ещё не проверялись.
- **Docker в WSL**: Ядра Docker, работающие внутри WSL, не показываются.

## 2026.11.0 - 2026-11-20

### Несовместимые изменения

- Идентификатор сменился на `dev.goodgood.taskmanager`: настройки, история и кэш предыдущей версии больше не читаются. ([95837de](https://github.com/acc0mplish/GoodGood/commit/95837de59af3b8a09dccb2cda8227b711465f275))
- Лицензия сменилась с AGPL-3.0-or-later на Apache-2.0, а идентификатор пакета winget стал acc0mplish.GoodGood. ([d12709b](https://github.com/acc0mplish/GoodGood/commit/d12709bb0b226c299c853eec18d05d0769c239c2))

### Новые возможности

- Проект переименован в GoodGood, корейский стал исходным языком ([95837de](https://github.com/acc0mplish/GoodGood/commit/95837de59af3b8a09dccb2cda8227b711465f275))
- Лицензия изменена на Apache License 2.0, адрес репозитория перенесён на acc0mplish ([d12709b](https://github.com/acc0mplish/GoodGood/commit/d12709bb0b226c299c853eec18d05d0769c239c2))
- Полосы прокрутки автоматически скрываются в стиле наложения Windows 11 ([baf1ffc](https://github.com/acc0mplish/GoodGood/commit/baf1ffca6c47f9cccc34638e127bf2b4ecbe5bd2))
- Номера версий переведены на схему YYYY.MM.N ([d8db761](https://github.com/acc0mplish/GoodGood/commit/d8db76133d4b638363257bb62c63decc0053bf88))

### Исправления

- Веб-сайт собирается даже при пустом списке спонсоров ([f9c2c50](https://github.com/acc0mplish/GoodGood/commit/f9c2c5007fa716153c7f454901fff8a3f97a505d))
