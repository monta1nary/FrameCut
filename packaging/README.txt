FrameCut @VERSION@ — быстрая обрезка видео
==========================================
(English below.)

ЗАПУСК
Распакуйте архив в любую папку (можно с пробелами и русскими буквами в пути)
и запустите FrameCut-@VERSION@\FrameCut.exe. Установка и права администратора
не нужны: всё нужное, включая FFmpeg, лежит в этой папке, программа находит
ffmpeg.exe и ffprobe.exe рядом с собой.

Если Windows пишет «Система Windows защитила ваш компьютер» (SmartScreen):
программа не подписана цифровой подписью, поэтому Windows не знает издателя.
Нажмите «Подробнее», затем «Выполнить в любом случае». Чтобы вопрос больше не
появлялся, можно до распаковки открыть свойства zip-файла и отметить
«Разблокировать».

ЧТО В ПАПКЕ
  FrameCut.exe   программа
  ffmpeg.exe,    FFmpeg @FFMPEG@ (GPL v3) — программа
  ffprobe.exe    запускает их для чтения и сохранения видео
  framecut.ico   иконка программы
  README.txt     этот файл
  LICENSE        лицензия FrameCut (MIT)
  THIRD_PARTY_LICENSES.txt  лицензии FFmpeg, шрифта Onest и библиотек одним файлом
  licenses\      те же лицензии по папкам: FFmpeg (GPL v3, где взять исходный
                 код), библиотеки, шрифт Onest (OFL), собственный код FrameCut (MIT)

FFMPEG
В папке ровно одна сборка: FFmpeg 6.0, «full build» с gyan.dev, 64 бита.
Лицензия — GPL v3 (licenses\ffmpeg-LICENSE-GPLv3.txt). FrameCut запускает
ffmpeg отдельным процессом и не связан с ним как библиотека.
  Исходный код: https://github.com/FFmpeg/FFmpeg/commit/ea3d24bbe3
  Сборки:       https://www.gyan.dev/ffmpeg/builds/
Кодирование на видеокарте NVIDIA (NVENC) этой сборкой требует драйвер 522.25
или новее; AV1 на NVIDIA — видеокарту RTX 40 или новее.

Программа ничего не пишет в свою папку. Настройки и журнал ошибок хранятся в
%APPDATA%\FrameCut (журнал — в папке logs), кэш миниатюр и логи экспорта — в
%LOCALAPPDATA%\FrameCut.

КОНТЕКСТНОЕ МЕНЮ ПРОВОДНИКА
В программе нажмите ⚙ (настройки):
  «Добавить в меню»   — подменю FrameCut на файлах mp4, mkv, mov, webm, avi;
  «Обновить»          — переписать пункты, например после переноса папки;
  «Убрать из меню»    — убрать пункты.
В Windows 11 подменю находится в «Показать дополнительные параметры»
(или Shift+F10). Пункты пишутся только для текущего пользователя.
Если папку с программой перенесли, при запуске FrameCut сам предложит
обновить пункты меню.

ОБНОВЛЕНИЕ
Закройте FrameCut и замените файлы в его папке файлами из нового архива
(или распакуйте новый архив поверх старого с заменой). Настройки сохранятся:
они лежат не в папке программы. То же самое программа может сделать сама:
⚙ → «О программе» → «Проверить обновления», затем «Обновить сейчас». Прежняя
версия останется рядом, к ней можно вернуться там же. Пока включено
«Проверять обновления», тот же запрос уходит в фоне раз в 3 дня, а о новой
версии скажет ссылка справа в нижней строке окна.

УДАЛЕНИЕ
1. ⚙ → «Убрать из меню» (иначе в проводнике останутся пункты FrameCut).
2. Закройте программу и удалите её папку.
3. Если не нужны настройки и кэш, удалите %APPDATA%\FrameCut и
   %LOCALAPPDATA%\FrameCut.

Если папку уже удалили, а пункты меню остались, выполните в PowerShell:
  Remove-Item 'HKCU:\Software\Classes\FrameCut.Menu' -Recurse
  'mp4','mkv','mov','webm','avi' | ForEach-Object { Remove-Item "HKCU:\Software\Classes\SystemFileAssociations\.$_\shell\FrameCut" -Recurse }
(или запустите FrameCut.exe --unregister-shell из любой копии FrameCut).

ПРОВЕРКА ФАЙЛА
Рядом с архивом лежит FrameCut-@VERSION@.zip.sha256 (или checksums.txt).
Сравните строку из него с выводом:
  Get-FileHash .\FrameCut-@VERSION@.zip -Algorithm SHA256


ENGLISH
=======

FrameCut @VERSION@ cuts videos fast, on top of FFmpeg.

RUNNING
Unpack the archive anywhere (spaces and non-Latin letters in the path are
fine) and run FrameCut-@VERSION@\FrameCut.exe. Nothing to install and no
administrator rights: FFmpeg is in this folder and FrameCut finds ffmpeg.exe
and ffprobe.exe next to itself. The interface is in English or Russian, as
Windows is; change it in ⚙ (Settings) → General.

If Windows says "Windows protected your PC" (SmartScreen): the program is not
signed. Click "More info", then "Run anyway". To avoid the question, open the
zip's properties before unpacking and tick "Unblock".

WHERE THINGS ARE KEPT
FrameCut writes nothing into its own folder. Settings and the error journal
(in logs): %APPDATA%\FrameCut; cache and export logs: %LOCALAPPDATA%\FrameCut.

IN THE FOLDER
  FrameCut.exe   the program
  ffmpeg.exe,    FFmpeg @FFMPEG@ (GPL v3), run by
  ffprobe.exe    FrameCut to read and write videos
  framecut.ico   the program's icon
  README.txt     this file
  LICENSE        FrameCut's license (MIT)
  THIRD_PARTY_LICENSES.txt  the licenses of FFmpeg, the Onest font and the libraries in one file
  licenses\      the same licenses by folder: FFmpeg (GPL v3, where its source
                 is), the libraries, the Onest font (OFL), FrameCut's own code (MIT)

FFMPEG
The folder holds exactly one build: FFmpeg 6.0, gyan.dev "full build", 64-bit.
Its license is GPL v3 (licenses\ffmpeg-LICENSE-GPLv3.txt). FrameCut runs
ffmpeg as a separate process and does not link to it.
  Source code: https://github.com/FFmpeg/FFmpeg/commit/ea3d24bbe3
  Builds:      https://www.gyan.dev/ffmpeg/builds/
NVIDIA video card encoding (NVENC) with this build needs driver 522.25 or
newer; AV1 on NVIDIA needs an RTX 40 or newer.

UPDATING
Close FrameCut and unpack the new archive over the old folder. Settings stay:
they are not kept in the program's folder.
The program can also do it itself: ⚙ → About → "Check for updates", then
"Update now". The previous version stays beside it and can be put back there.

REMOVING
⚙ → General → "Remove from the menu" (if you added the Explorer menu), close
FrameCut and delete its folder; if you want, also %APPDATA%\FrameCut and
%LOCALAPPDATA%\FrameCut.

CHECKING THE FILE
Compare the line in FrameCut-@VERSION@.zip.sha256 (or checksums.txt) with:
  Get-FileHash .\FrameCut-@VERSION@.zip -Algorithm SHA256
