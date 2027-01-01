# 서버 코어와 CLI

GoodGood 창은 Windows 데스크톱과 DirectX 11 장치가 있어야 하지만, Windows Server Core처럼 데스크톱 경험과 GPU가 없는 환경에서는 같은 실행 파일을 `--cli`로 실행해 콘솔에서 사용합니다. 이 모드는 창, 알림 영역, 바로 가기, 단일 인스턴스 잠금, DirectX 장치를 만들지 않고 명령 하나를 실행한 뒤 종료합니다.

창 모드 GUI는 대화형 데스크톱 세션의 보이는 창 스테이션(`WSF_VISIBLE`)이 필요합니다. 서비스나 OpenSSH, 비대화형 예약 작업처럼 창 스테이션이 보이지 않는 세션에서 창 모드로 실행하면 수집을 시작하기 전에 이를 확인해 세션 번호와 창 스테이션 플래그를 진단 로그와 표준 오류에 남기고 0이 아닌 코드로 끝납니다. 이 환경에서는 `--cli`를 사용합니다. 주 창 생성이 다른 이유로 실패해도 수집 세션 중지 같은 정리를 거쳐 오류로 끝납니다.

```powershell
goodgood.exe --cli system
goodgood.exe --cli processes --sort cpu --limit 20
goodgood.exe --cli --json processes --filter svchost
```

`--cli`는 첫 번째 인수여야 합니다. 전역 옵션과 명령 옵션은 순서와 관계없이 `--json`을 받습니다.

| 전역 옵션 | 설명 |
|---|---|
| `--json` | 결과를 JSON으로 출력합니다. 키는 `pid`, `createTime`, `memory`처럼 인터페이스의 스냅숏과 같은 camelCase를 씁니다. |
| `--locale <태그>` | 출력 언어를 `ko-KR`, `en-US`, `es-ES`, `de-DE`, `ja-JP`, `fr-FR`, `ru-RU` 중 하나로 정합니다. 생략하면 `GOODGOOD_LOCALE`, Windows 표시 언어 순으로 고릅니다. |

## 명령

| 명령 | 내용과 옵션 |
|---|---|
| `system` (`status`) | CPU, 메모리, 커밋, 프로세스·스레드·핸들 수, 가동 시간을 출력합니다. CPU 비율을 계산하도록 약 1초 샘플링합니다. |
| `processes` (`ps`) | 프로세스 목록입니다. `--sort cpu\|mem\|pid\|ppid\|name\|io\|threads\|handles`(기본 `cpu`), `--limit N`, `--filter TEXT`(이름·경로·설명·PID 부분 일치), `--pid PID` |
| `services` | Windows 서비스 목록입니다. `--state running\|stopped\|all`, `--filter TEXT`(서비스 이름·표시 이름·설명·PID) |
| `service <이름> start\|stop\|restart` | 서비스를 제어합니다. 관리자 권한 또는 사용 권한이 부여된 GoodGood 권한 있는 서비스가 필요합니다. |
| `service <이름> start-type auto\|autoDelayed\|manual\|disabled` | 서비스 시작 유형을 바꿉니다. |
| `connections` (`netstat`) | TCP/UDP 끝점, 소유 PID, 방향, 범위, 잘 알려진 서비스를 JSON에는 모두, 표에는 방향과 서비스를 표시합니다. `--state STATE`, `--pid PID`, `--port PORT`(로컬 또는 원격), `--protocol tcp\|tcp6\|udp\|udp6\|ipv4\|ipv6`, `--filter TEXT` |
| `startup` | 로그인 시 시작하는 프로그램 목록입니다. `--state enabled\|disabled\|all`, `--filter TEXT` |
| `startup enable\|disable <ID>` | 시작 항목을 켜거나 끕니다. `ID`는 `startup --json`의 `id` 값입니다. |
| `kill <PID> [--tree] [--force]` | 프로세스를 끝냅니다. `--tree`는 자식 프로세스를 함께 끝내고, `--force`는 관리자 권한으로 직접 실행 중일 때 중요한 프로세스 확인을 건너뜁니다. 관리자 권한 또는 권한 있는 서비스가 필요합니다. |
| `audit` | KISA 2026 Windows 취약점 점검을 실행해 요약과 항목 표를 출력합니다. `--profile server\|pc`(생략하면 Windows 종류에 따라 선택), `--only vulnerable`. [보안 점검](#보안-점검)을 참고합니다. |
| `audit report --out <경로>` | 점검 결과를 파일로 저장합니다. `--format html\|json\|csv\|pdf\|hwpx\|xlsx`, `--asset-id <값>`, `--include-sensitive`, `--overwrite`, `--profile server\|pc`. 형식을 생략하면 확장자(`.json`, `.csv`, `.pdf`, `.hwpx`, `.xlsx`, 그 밖에는 HTML)로 정합니다. |
| `audit evidence --out <폴더>` | 제출용 증적 폴더를 저장합니다. `--before <이전 report.json>`, `--attach <번호>=<PNG 파일>`(여러 번 지정 가능), `--capture`, `--logs`, `--mark title\|watermark\|none`, `--asset-id <값>`, `--include-sensitive`, `--profile server\|pc`. [증적 폴더](#증적-폴더)를 참고합니다. |
| `devices` | 연결된 장치 목록과 판정 결과를 요약과 표로 출력합니다. `--all`, `--out <경로>`, `--overwrite`, `--json`. [장치 목록](#장치-목록)을 참고합니다. |
| `settings export <파일>` | 현재 설정과 화면 기본 설정을 설정 파일 JSON로 내보냅니다. [설정 내보내기와 가져오기](#설정-내보내기와-가져오기)를 참고합니다. |
| `settings import <파일>` | 설정 파일을 확인해 이 계정의 설정과 화면 기본 설정에 적용합니다. |
| `version` | 버전을 출력합니다. |

프로세스와 kill은 같은 프로세스 인스턴스인지 확인하기 위해 수집한 생성 시간을 함께 사용하므로, PID가 재사용된 뒤 다른 프로세스를 끝내지 않습니다. 서비스 제어와 프로세스 종료는 창의 호스트와 같이 권한 있는 서비스가 실행 중이면 그 서비스를 거치고, 없으면 현재 계정 권한으로 실행합니다.

## 보안 점검

```powershell
goodgood.exe --cli audit
goodgood.exe --cli --json audit --profile server --only vulnerable
goodgood.exe --cli audit report --out C:\reports\srv01.html --asset-id SRV01
```

- 점검은 설정을 읽기만 합니다. 조치 기능은 기본으로 켜져 배포 빌드에 `audit apply`, `audit rollback`, `audit history` 명령이 들어가며, 기능을 끈 빌드(`--no-default-features`)에는 점검 명령만 있습니다. 점검을 마치면 취약 항목이 있어도 종료 코드는 `0`이므로, 자동화에서는 `--json` 결과의 `summary`나 `findings[].status`로 판정합니다.
- `audit`의 표와 JSON은 계정 이름, 공유, 경로처럼 민감한 값을 항상 가립니다. `--only vulnerable`은 항목 목록만 줄이며 요약은 전체 점검 항목을 셉니다.
- 파일 형식은 `--format`(`html`, `json`, `csv`, `pdf`, `hwpx`, `xlsx`)으로 정하며, 생략하면 확장자(`.json`, `.csv`, `.pdf`, `.hwpx`, `.xlsx`, 그 밖에는 HTML)로 정합니다. HTML은 외부 자원과 스크립트가 없는 한 파일이며 인쇄할 수 있습니다. CSV는 UTF-8 BOM으로 저장하고 수식으로 해석될 수 있는 셀 앞에 `'`를 붙이며, 고지 문구는 담지 않습니다. PDF, HWPX, XLSX는 제출과 취합에 쓸 수 있는 문서로 저장하며, PDF에는 쓴 글자의 글꼴만 부분집합으로 들어갑니다. `audit apply --out`은 HTML·JSON·CSV만 받으며 `.pdf`, `.hwpx`, `.xlsx` 확장자를 거부합니다.
- 민감한 값의 원문은 `--include-sensitive`로 저장한 파일에만 들어갑니다. 취약점 목록만으로도 공격에 쓰일 수 있으므로 파일의 접근을 제한합니다.
- 기존 파일은 `--overwrite`를 지정한 경우에만 덮어씁니다. 덮어쓴 파일은 기존 접근 권한을 유지하며, 대상이 링크이면 저장하지 않습니다.
- 표준 권한에서는 일부 항목을 읽지 못하며 읽지 못한 값은 양호로 판정하지 않습니다. 이 점검은 자체 점검이며 정식 취약점 분석·평가를 대신하지 않습니다.

### 증적 폴더

```powershell
# 조치 전
goodgood.exe --cli audit evidence --out C:\evidence\srv01-before --asset-id SRV01
# 조치 후: 이전 리포트와 비교하고 직접 찍은 화면을 첨부
goodgood.exe --cli audit evidence --out C:\evidence\srv01-after --asset-id SRV01 --before C:\evidence\srv01-before\report.json --attach W-04=C:\shots\lockout.png
```

| 파일 | 내용 |
|---|---|
| `evidence.html` | 항목별 전후 비교와 첨부 화면. 첨부 화면까지 한 파일에 들어 있어 브라우저에서 PDF로 인쇄할 수 있습니다 |
| `evidence.csv` | 항목별 한 줄: 조치 전후 판정과 값, 변경 내용, 이미지와 첨부 파일 이름 |
| `images\<번호>.png` | 항목마다 한 장씩 그린 증적 이미지 |
| `attachments\<번호>-<순번>.png` | `--attach`로 지정한 화면 |
| `report.html`, `report.csv`, `report.json`, `report.pdf`, `report.hwpx`, `report.xlsx` | `audit report`와 같은 리포트. HTML·PDF·HWPX·XLSX에는 항목별 증적 이미지와 첨부 화면, 예외 사유가 들어가고 CSV·JSON에도 같은 내용과 예외 사유가 들어갑니다. `report.json`은 다음 증적의 `--before`로 씁니다 |
| `SHA256SUMS.txt` | 나머지 모든 파일의 SHA-256 |

- 증적 이미지는 GoodGood이 읽은 값으로 그린 것이며 Windows 설정 창을 찍은 화면이 아닙니다. 이미지에도 이 내용이 적힙니다. 심사 기관이 Windows 화면을 요구하면 `--capture`로 함께 찍거나 해당 창을 직접 찍어 `--attach`로 첨부합니다.
- `--mark`는 GoodGood이 만들거나 찍은 이미지에 컴퓨터 이름, 자산 ID, 항목 번호, 시각을 표시하는 방법입니다. `title`(기본값)은 이미지 위에 제목 표시줄을 덧붙이고, `watermark`는 이미지를 가로지르는 대각선 위 세 곳에 옅게 겹칩니다(작은 그림은 가운데 한 곳). `none`은 표시하지 않습니다. `--attach`로 넣은 파일에는 표시하지 않습니다. `audit apply --evidence`는 `title`로 표시합니다.
- `--capture`는 항목별 Windows 설정 창(로컬 보안 정책, 서비스, 방화벽 등)을 차례로 열어 그 창만 찍고 닫습니다. 설정은 바꾸지 않습니다. 몇 분 걸리며, 끝날 때까지 열린 창을 조작하지 않습니다. 로그인한 데스크톱에서 관리자 권한으로 실행해야 대부분의 항목을 찍을 수 있고, 찍지 못한 항목은 사유와 함께 출력합니다. 계정, 공유, 시간 서버, 데이터 원본의 이름이 보이는 창은 `--include-sensitive`를 지정할 때만 찍습니다. 저장된 암호가 보일 수 있는 창(W-30, W-31, W-52, PC-12)은 열지 않습니다. 대상 화면은 [Windows 화면 증적](../development/kisa-evidence-screens.md)을 참고합니다.
- `--logs`는 최근 30일의 로그온 실패, 감사 정책 변경, 로그 지우기 이벤트를 항목별 건수 요약 파일(`logs\<번호>.csv`)로 함께 저장하며 기본값은 꺼짐이고 보안 로그 요약은 관리자 권한이 있어야 읽습니다.
- 이미지의 값은 600자까지만 표시하며, 넘으면 `evidence.csv`에 전체 값이 있다고 적습니다. Server Core처럼 출력 언어의 글꼴이 없는 Windows에서는 저장하지 않으므로 `--locale en-US`처럼 다른 언어를 지정합니다.
- 첨부 화면은 PNG만 받습니다. 한 장에 20MB와 4,000만 화소, 전체 100장과 200MB까지입니다. 파일 이름을 바꾸고, 이미지 안의 부가 정보(작성자, 시각 등)를 지우고, 투명한 부분은 흰색으로 합치지만 **화면에 보이는 내용은 가리지 않습니다**. 계정 이름이나 IP 주소가 보이면 첨부하기 전에 가립니다.
- `--before`에는 같은 점검 대상(서버, PC)에서 먼저 저장한 JSON 리포트를 지정합니다. 자산 ID가 서로 다르거나 현재 점검보다 나중에 만든 리포트는 거부합니다. 리포트에는 컴퓨터를 식별하는 값이 없으므로 같은 컴퓨터의 것인지는 확인하지 못합니다. 증적에는 이전 리포트의 자산 ID, 운영 체제, SHA-256을 함께 적고, 두 자산 ID를 대조하지 못하면 담당자 확인이 필요하다고 표시합니다. 두 번 모두 같은 `--asset-id`를 지정하는 것이 좋습니다.
- 폴더는 새로 만들거나 비어 있어야 하며, 새로 만들 때는 상위 폴더가 있어야 합니다. 저장에 실패하면 만든 파일을 지웁니다.
- `SHA256SUMS.txt`는 만든 뒤 파일이 바뀌었는지 확인하는 용도입니다. 파일을 바꿀 수 있는 사람은 이 파일도 바꿀 수 있으므로, 저장할 때 출력되는 `SHA256SUMS.txt`의 SHA-256을 제출 문서 등 다른 곳에 따로 적어 둡니다.

## 장치 목록

```powershell
goodgood.exe --cli devices
goodgood.exe --cli devices --json
goodgood.exe --cli devices --all --out C:\reports\srv01-devices.csv
goodgood.exe --cli devices --out C:\reports\srv01-devices.html --overwrite
```

- 연결된 장치와 드라이버 문제, USB·PCIe 연결 속도 판정을 요약과 표로 출력합니다. 화면과 저장 파일과 같은 물리 장치 묶음 기준의 행과 판정·건수를 씁니다. 관리자 권한, 권한 있는 서비스나 화면이 필요하지 않으며 창을 만들지 않습니다.
- `--all`을 지정하면 기본으로 숨기는 소프트웨어 장치도 포함합니다. 문제 코드가 있는 소프트웨어 장치는 기본으로도 표시하며, 기본 형식에서는 표에서 뺀 소프트웨어 장치 수를 함께 적습니다.
- `--out <경로>`를 지정하면 파일로 저장합니다. 확장자가 `.csv`이면 CSV로, 그 밖에는 HTML로 저장합니다. HTML은 외부 파일과 스크립트가 없는 한 파일이며 인쇄할 수 있습니다. CSV는 UTF-8 BOM으로 저장하고 수식으로 해석될 수 있는 셀 앞에 `'`를 붙입니다.
- `--json`은 저장 파일과 같은 구조체를 JSON으로 출력하며, `--out`과 함께 쓰면 저장 결과와 요약을 JSON으로 출력합니다. 기존 파일은 `--overwrite`를 지정해야 덮어쓰며 링크는 따라가지 않습니다. 잘못된 인수는 종료 코드 `2`, 저장 실패는 `1`입니다.
- 값이 없는 항목은 "보고하지 않음"으로 적습니다. USB 10,000은 "10 Gbps 이상", USB 1은 "1.5 Mbps"로 적습니다. PCIe·USB 연결 속도를 일부만 읽었거나 하나도 읽지 못했으면 그 사실을 적습니다.
- 저장 파일과 JSON에는 만든 시각(`createdAt`)과 연결 속도를 읽은 시각(`readAt`)을 함께 적습니다. 명령줄 실행에서는 두 시각 모두 조회 시각입니다.
- 파일에는 컴퓨터 이름, 사용자 이름, 일련번호, 블루투스 주소, 인스턴스 ID, 사용자가 붙인 장치 이름이 들어가지 않습니다. 일반 장치는 제조사와 모델 또는 드라이버 설명을, 블루투스 장치는 보고하는 이름이 사용자가 붙인 이름일 수 있으므로 종류와 버스가 보고한 모델만 적고 제조사·드라이버·하드웨어 ID·속도는 비우며, 하드웨어 ID는 일반 장치에서 제조사와 제품 번호까지만 적습니다. 일련번호를 선택해 넣는 옵션은 아직 없습니다.
- 메인보드, BIOS, CPU와 메모리 모듈 정보도 같은 파일에 들어가며, 가상 머신이면 메모리 속도 참고를 적지 않습니다.

## 설정 내보내기와 가져오기

```powershell
goodgood.exe --cli settings export C:\deploy\goodgood-settings.json
goodgood.exe --cli settings import C:\deploy\goodgood-settings.json
```

여러 PC에 같은 설정을 배포할 때 씁니다. 파일 형식과 담는 항목, 가져오기 규칙은 [설정](settings.md#설정-내보내기가져오기)의 “설정 내보내기·가져오기” 절과 같습니다. 설정 파일은 `%APPDATA%\<식별자>\settings.json`과 `preferences.json`을 읽어 만들며, 가져오기는 형식과 크기(최대 1 MiB), 바로 가기 조합을 확인한 뒤 화면 기본 설정 파일과 설정 파일을 차례로 바꿉니다. 가져오기 직전의 설정은 `%LOCALAPPDATA%\<식별자>\settings-backups`에 가져오기 사유의 자동 백업으로 남깁니다. 설정 저장에 실패하면 화면 기본 설정을 되돌리고 되돌리지 못하면 오류로 알립니다. 형식이 틀리거나 손상된 파일은 아무것도 바꾸지 않습니다.

- 가져오기는 앱이 실행 중이면 거부하고 이유를 출력합니다. 실행 중인 앱은 메모리의 설정을 다음 저장 때 다시 덮어쓰므로 앱을 종료한 뒤 실행합니다. 내보내기는 앱 설정 파일을 원자적으로 읽으므로 실행 중에도 할 수 있습니다. 설정 파일이 손상되었으면 기본값으로 내보내고 파일을 옮기지 않습니다.
- 이 컴퓨터의 제외 항목(온보딩·지난 버전 상태, 커널 센서, 창 위치, 실행했던 프로그램 목록)과 화면 기본 설정 허용 목록 밖의 키는 그대로 두며, 꺼져 있던 커널 센서와 자동 업데이트 확인은 가져오기만으로 켜지지 않습니다.
- `--json`은 `exported`, `path`, `bytes` 또는 `imported`, `changedSettings`, `changedPreferences`, `rules`, `unknownKeys`를 한 줄로 출력합니다. 사람이 읽는 출력은 바뀐 설정 수, 화면 기본 설정 수, 함께 가져온 규칙 수, 무시한 알 수 없는 항목 수를 알립니다.

## 출력과 종료 코드

- 사람이 읽는 표는 UTF-8로 출력하며, 콘솔에 연결된 경우 코드 페이지를 프로세스 실행 동안 UTF-8로 바꾼 뒤 원래대로 복원합니다.
- JSON은 한 줄로 출력합니다. 오류는 표준 오류로 나가며 종료 코드 `2`는 잘못된 명령이나 옵션, `1`은 실행 실패, `0`은 성공입니다.
- 프로세스 요약에는 이름·경로·설명, CPU 비율, 전용 작업 집합(`memory`), 작업 집합, 커밋, I/O 속도, 스레드·핸들 수, 세션, GPU·네트워크 값이 들어갑니다. 하드웨어 GPU가 없는 서버에서는 GPU 값이 0이고 GPU 열은 표시되지 않습니다.
- `processes`와 `kill`의 프로세스별 네트워크 값은 관리자 권한에서 ETW를 시작할 수 있을 때만 채워집니다. 표준 권한에서는 0으로 남습니다.

## GUI와의 차이

CLI는 서버 운영과 자동화를 위한 읽기 위주 명령, 보안 점검, 프로세스·서비스 제어와 설정 파일 배포(`settings export`·`import`)를 제공합니다. 창 기반 기능인 성능 곡선, 기록, 트래픽 프록시, 컨테이너, 규칙, 업데이트, 알림 영역은 포함하지 않습니다. GPU 없는 Windows Server의 GUI 실행은 Desktop Experience와 WARP가 필요하며 [하드웨어 데이터](hardware-data.md#시스템-호환-범위)를 참고합니다.
