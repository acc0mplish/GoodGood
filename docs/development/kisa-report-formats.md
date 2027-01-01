# 점검 리포트의 PDF·HWPX·XLSX 계획

## 목적

점검 결과를 PDF, HWPX, XLSX 파일로도 저장하고 인쇄한다. "출력"은 파일 저장과 인쇄 둘이다. 제출과 취합에 바로 쓸 수 있는 문서를 GoodGood 안에서 만들되, 실행 파일 `goodgood.exe`는 지금의 34.1 MiB에서 10 MB까지만 늘린다. HTML, JSON, CSV 리포트는 [점검 구현 계획](kisa-audit-plan.md)의 리포트 절에 있다.

## 결론

- 세 형식 모두 **읽거나 고치는 기능 없이 파일만 쓰는 인코더**를 넣는다. HWPX와 XLSX는 ZIP 안의 XML이고 PDF는 객체와 압축 스트림이다. 조판 엔진, 오피스 엔진, 외부 프로그램은 넣지 않는다.
- **글꼴은 Pretendard와 Freesentation을 함께 넣는다.** 둘 다 SIL OFL 1.1이고 한글 11,172자가 전부 있다. 보통(400), 보통 굵게(500), 굵게(700) 세 굵기, 여섯 파일을 brotli로 눌러 넣어 5.73 MB이다. 한글이 아닌 글자는 화면에서는 지금의 언어별 글꼴 목록으로, PDF에서는 Windows 글꼴로 대신한다.
- **설정에 "글꼴" 항목**을 둔다. 시스템 글꼴(기본), Pretendard, Freesentation 중에서 고르면 화면 전체와 리포트 세 형식에 같은 글꼴이 적용된다.
- 실행 파일은 **8 MB 안팎**만 늘어난다. 근거는 아래 표와 같고 `work/int`에 합친 뒤 릴리스 빌드로 잰다.
- 인코더와 글꼴은 OS와 화면에 의존하지 않는 새 crate `goodgood-document`에 둔다. 리포트를 문서 모델로 옮기는 코드는 `goodgood-app`에 두고, 민감한 값을 가리는 규칙과 문자 필터는 `goodgood-core`의 `audit::report`가 공개하는 함수를 써서 HTML·CSV와 같게 한다. 새 의존성과 글꼴은 권한 있는 서비스의 빌드에 들어가지 않는다.
- XLSX는 `rust_xlsxwriter`가 쓴다. HWPX와 PDF는 직접 쓴다.
- PDF의 글꼴은 **쓴 글자만 부분집합**으로 넣는다. HWPX와 XLSX는 글꼴 이름만 적는다.
- 쪽 배치는 PDF를 위해 한 번만 하고, 인쇄는 같은 쪽 목록을 프린터에 그린다.
- 같은 리포트에서는 같은 바이트가 나온다. 파일에 남는 계정 이름과 현재 시각은 쓰지 않는다. XLSX 문서 속성과 PDF의 만든 시각은 리포트의 점검 시각이고 ZIP 항목의 시각은 1980-01-01로 고정한다.
- CLI `audit report`의 형식을 여섯 가지(HTML, JSON, CSV, PDF, HWPX, XLSX)로 늘린다. 화면에는 "리포트 저장…" 단추와 "인쇄" 단추를 둔다. "리포트 저장…"은 리포트 폴더에 여섯 형식과 항목별 증적·첨부·촬영 화면, 예외 사유를 모두 저장한다. 인쇄는 화면에서만 한다.

## 크기 근거

개발 머신(Windows 11, rustc 1.100.1, `x86_64-pc-windows-msvc`)에서 GoodGood과 같은 릴리스 설정(fat LTO, `codegen-units = 1`, `opt-level = 3`, `panic = "abort"`, `strip`)으로, 같은 일을 하는 작은 프로그램에 후보를 하나씩 넣고 뺀 뒤 실행 파일 크기를 비교했다(2026-12-28).

| 넣은 것 | 실행 파일 증가 | 쓰임 |
|---|---|---|
| `rust_xlsxwriter` 0.107 (`zip` 포함) | 1.41 MB | XLSX |
| `subsetter` 0.2.6 (기본 기능 끔) | 0.13 MB | PDF용 글꼴 부분집합 |
| `skrifa` 0.44 | 0.02 MB | 글리프 번호·글자 폭·삽입 허용 조회 |
| `subsetter` 0.2.6 (기본 기능) | 0.66 MB | 비교 대상 |
| `printpdf` 0.14 (기본 기능 끔) | 1.09 MB | 비교 대상 |
| `ttf-parser` 0.25.1 | 0.08 MB | 비교 대상 |
| `zip` 9 (deflate) | 0.43 MB | `rust_xlsxwriter`에 이미 들어 있다 |
| `flate2` 1.1 | 0.04 MB | 이미 GoodGood에 있음 |

- 지금 `goodgood.exe`는 35,752,960 바이트(34.1 MiB)이다. 새로 들어가는 세 crate의 합은 1.56 MB이고 글꼴이 5.73 MB, 직접 쓰는 코드가 더해진다.
- `subsetter`의 기본 기능 `variable-fonts`는 `skrifa`·`write-fonts`·`kurbo`를 더 가져오므로 `default-features = false`로 쓴다.
- 글꼴을 통째로 넣은 PDF는 파일 하나가 7.5 MB이다(맑은 고딕 13.4 MB를 압축). 쓴 글자만 넣은 PDF는 항목 82개의 제목·판정 기준·조치 방법·영향을 12쪽에 적어 119 KB이다(글꼴 부분집합 143 KB, 압축 뒤 89 KB).
- `printpdf`는 기본 기능을 끄면 글꼴을 부분집합으로 만들지 않아 글꼴 전체가 들어간다. 부분집합 기능은 `azul-layout`을 함께 가져온다.

## 하지 않는 것

| 후보 | 쓰지 않는 이유 |
|---|---|
| `rhwp` crate | HWP·HWPX를 읽고 고치고 그리는 엔진이다. Rust 소스가 약 105만 줄이고 필수 의존성만 51개이며, 기본 기능에 PDF·오피스 파일 가져오기와 웹 글꼴 내려받기가 딸려 온다. 리포트 한 장을 쓰는 데 쓰지 않는다 |
| Typst | 문서를 조판하는 언어 처리계 전체를 넣어야 하고 0.x 버전에서 인터페이스가 계속 바뀐다. 빌드 시간과 배포본 크기를 함께 늘린다 |
| Edge로 HTML을 PDF로 인쇄 | 실행 파일은 늘지 않지만 서버에 Edge가 없거나 실행이 막혀 있으면 리포트가 나오지 않는다. 보안 점검 대상에서 외부 브라우저를 띄우는 일이기도 하다 |
| Windows 글꼴을 리포트의 기본 글꼴로 쓰기 | 영문 Windows와 Server Core에서 한글·일본어 글꼴은 선택 기능이라 서버에서 리포트가 나오지 않을 수 있다. Windows 글꼴은 번들 글꼴에 없는 글자를 찾을 때만 읽는다 |
| 한자·가나·키릴 글꼴 더 넣기 | 한글이 아닌 글자는 시스템 글꼴로 대신한다. Pretendard JP의 보통·굵은 굵기는 OTF 두 파일이 7.4 MB이다 |
| 글꼴을 시스템에 설치 | 머신의 설정을 바꾸지 않는다. 글꼴은 실행 파일 안에서만 쓰므로 업데이트와 휴대 복사에서도 같은 글꼴이 나온다 |
| `.hwp`(HWP 5.0 바이너리) | OLE 복합 파일과 이진 레코드를 써야 한다. HWPX는 한글 2010 이후에서 열리고 받는 쪽에서 `.hwp`로 저장할 수 있다 |
| PDF 읽기, 미리 보기 | PDF를 그리는 데는 읽기 엔진이 필요하다. 미리 보기는 만들지 않고 PDF를 저장해 확인한다 |
| PDF/A, 태그 PDF | 요구가 없다. 글자 검색과 복사에 필요한 `ToUnicode`만 넣는다 |
| CLI 인쇄, 무인 설치 리포트의 형식 | CLI에는 파일 저장만 둔다. 무인 설치(`/KISA`)가 만드는 리포트의 형식은 설치 옵션을 구현할 때 정한다 |

## 구조

```text
audit::Report ──► goodgood_app::report::document() ──► Document ──┬─► xlsx::encode()  ──► .xlsx
                  (가림 규칙은 core의 audit::report)   (모델)   ├─► hwpx::encode()  ──► .hwpx
                                                                └─► layout::paginate() ──► Pages ──► pdf::encode() ──► .pdf
goodgood-document::font (번들 글꼴) ──┬─► pdf::encode()                                └─► 프린터 DC (인쇄)
                                     └─► 호스트의 화면 글꼴 (add_fonts)
```

- `Document`는 제목, 언어, 점검 시각, 글꼴과 `Sheet` 목록이다. 쪽 설정과 머리말·꼬리말은 2단계에서 더한다. `Sheet`는 이름과 블록을 가진다. 블록은 제목, 레이블과 값의 목록, 문단(고지 포함), 글머리 목록, 표, 항목(제목과 레이블·값·증적, 증적 그림), 쪽 나눔이다. 시트 이름은 XLSX의 시트 탭과 PDF의 책갈피가 된다. 문서 제목과 절 제목은 제목 블록으로 그려 PDF·HWPX·XLSX 모두에 보인다. 항목 안의 부분(레이블·값, 증적 목록, 예외 사유 빈칸, PNG 그림)은 넣은 순서대로 그린다.
- 내용과 순서는 HTML 리포트(`html_page`)를 따른다. 머리말(OS, 도메인, 프로필, 점검 권한), 고지 문구, 준수율과 산식, 영역별·중요도별 분해, 먼저 조치할 항목, 항목별 현재 값과 판정 기준, 조치 방법, 조치 전값과 뒤값, `pendingRestart`·`pendingSignIn`·`partial` 표시, 예외 사유다. 화면에서 예외 사유를 적었으면 그 글자를 넣고, 비어 있으면 쓰기 빈칸을 둔다.
- 리포트는 세 시트로 나눈다. **요약**, **점검 결과**(항목 표), **조치 내역**(바꾼 설정의 앞뒤 값, 기록이 있을 때만)이다.
- 민감한 값 가리기, 자산 ID, 점검 시각, 예외 사유(`Options.exceptions`)는 `Options`와 `HistoryEntry`를 그대로 따른다. 화면의 리포트 저장과 인쇄는 항목 세부 정보에서 첨부한 화면과 "Windows 화면 모두 찍기"로 찍은 화면을 HTML의 `figure`/문서의 그림 항목으로 함께 넣으며, 원문 포함을 끄면 계정 이름이 보이는 찍은 화면을 뺀다. 자동으로 그린 증적 이미지 뒤에 첨부한 화면이 항목 순서대로 이어진다. 저장 폴더의 `report.html`·`report.pdf`·`report.hwpx`·`report.xlsx`에는 항목별 증적 이미지와 첨부·촬영 화면, 예외 사유가 모두 들어가고, `report.csv`·`report.json`에는 같은 내용의 예외 사유가 들어간다. 첨부한 화면은 `evidence.html`, `evidence.csv`와 항목별 파일에도 함께 있다. 파일 어느 곳에도 계정 이름, 컴퓨터 이름, 명령줄을 적지 않는다.
- 형식 여섯 가지를 나타내는 열거형은 `goodgood-app`의 `report` 모듈이 정한다. `goodgood-core`의 `Format`은 세 가지 그대로 둔다. core는 권한 있는 서비스의 빌드에 들어가고 세 인코더는 그 밖에 있다.
- 문단과 셀 값은 `goodgood_app::report::document()`가 core가 HTML `escape()`에서 하는 것과 같은 문자 필터를 거쳐 `Document`에 넣는다. XML에 쓸 수 없는 제어 문자와 양방향 재정의 문자(U+202A–202E, U+2066–2069)는 U+FFFD로 바꾼다. 인코더는 받은 문자열을 그대로 쓰고 HWPX 인코더만 XML 이스케이프를 더한다.

## 글꼴

| 글꼴 | 파일 | 원본 | brotli | 한자 | 가나 | 키릴 |
|---|---|---|---|---|---|---|
| [Pretendard](https://github.com/orioncactus/pretendard) 1.3.9 | Regular, Medium, Bold | 2,725,828 / 2,701,192 / 2,661,752 | 878,458 / 892,557 / 910,001 | 0 | 184 | 254 |
| [Freesentation](https://github.com/Freesentation/freesentation) 2.001 | Regular, Medium, Bold | 2,695,384 / 2,680,896 / 2,651,336 | 1,005,936 / 1,011,161 / 1,035,313 | 1,801 | 0 | 0 |

- 두 글꼴 모두 TrueType(`glyf`)이고 OS/2 `fsType`이 0이라 삽입과 부분집합에 제한이 없다. 크기는 바이트이고 압축은 수준 11이다. 둘 다 한글 11,172자를 갖고 있고, 한국어 화면 문구의 글자 720자 중 없는 것은 `☰`와 언어 선택 목록의 다른 언어 이름뿐이다. 화면 글꼴은 `LABEL_WEIGHT`로 500을 81곳, 600을 19곳에 쓴다. 400과 700만 넣으면 500이 보통 글자로 그려져 강조가 사라지므로 500을 함께 넣고, 600은 700으로 그린다.
- 파일은 `crates/goodgood-document/fonts/`에 눌린 채로 넣고 `scripts/fonts.mjs`가 공개 배포본에서 만든다. `pack`은 원본의 SHA-256을 확인하고, 번들의 SHA-256을 기록해 두고 테스트와 `--check`가 푼 바이트와 비교한다. Freesentation은 이름표만 표준으로 정규화해 넣고(가족 이름 `Freesentation`, 하위 이름 Regular·Medium·Bold) 나머지 표는 원본 그대로이다. Freesentation은 저장소의 최신 릴리스 표시가 v1.006이지만 `main`에 나중에 올라온 `Freesentation-2.001.zip`(커밋 `85ae41bf`, SHA-256 `73c859c9…aacd84`)을 고정한다. 푼 바이트는 `Box::leak`으로 `&'static [u8]`을 만들어 두고 family마다 한 번만 푼다. 텍스트 시스템은 글꼴 데이터의 포인터를 그대로 들고 쓰므로 `Cow::Owned`로 넘기지 않는다.
- **화면**: 설정에서 고른 글꼴이 번들 글꼴이면 세 파일을 풀어 텍스트 시스템의 `add_fonts`에 `Cow::Borrowed`로 올린다. family마다 한 번만 올린다. 굵기는 500을 Medium 파일로, 600과 700을 Bold 파일로 그린다. `installed_font`와 `fallbacks`가 family를 고를 때 번들 이름을 `theme.json` 목록 앞에 붙이고, 둘의 `OnceLock` 캐시는 고른 글꼴을 키로 두어 글꼴을 바꾸면 비운다. 시작할 때는 `Prefs::load` 뒤 `theme::apply` 앞에 올리고, 설정을 바꿀 때는 캐시를 비운 뒤 테마를 다시 적용해 다시 그린다. 고정 폭 글꼴은 그대로다. 줄 높이는 글꼴 크기의 1.4배로 고정돼 있어 행 높이는 바뀌지 않는다. 표의 열 폭 캐시는 `tables.rs`의 `restyled`에 `cx.theme().font_family`를 더해 글꼴이 바뀌면 다시 재고, 셀 캐시는 글자 크기를 바꿀 때와 같이 무효화한다. 작업 표시줄과 알림 영역의 글자는 GDI의 시스템 글꼴 그대로다.
- **리포트**: PDF는 고른 글꼴을 부분집합으로 넣는다. 시스템 글꼴을 골랐을 때 PDF는 Pretendard를 넣는다. 시스템 글꼴은 파일에 넣을 수 없고 어느 머신에서 만들어도 같은 파일이 나와야 하기 때문이다. HWPX와 XLSX는 글꼴 이름을 적는데, 시스템 글꼴일 때 "맑은 고딕"을 적는다. 받는 쪽에 그 글꼴이 없거나 GDI 이름만 보는 프로그램이면 기본 글꼴로 보여준다(Freesentation의 GDI 이름은 굵기마다 "Freesentation 4 Regular"처럼 나뉘어 있다).
- **한글이 아닌 글자**: 화면은 지금처럼 언어별 글꼴 목록으로 대신한다. PDF는 번들 글꼴에 없는 글자를 `GetWindowsDirectoryW`가 알려 주는 Windows 디렉터리의 `Fonts`에서 후보 파일(`malgun.ttf`·`malgunbd.ttf`, `YuGothR.ttc`·`YuGothB.ttc`의 첫 면, `meiryo.ttc`의 첫 면, `seguisym.ttf`)을 찾아 그 글자만 넣는다. 시스템 호출이 실패할 때만 `WINDIR`을 쓰고, 그 값이 로컬 고정 드라이브의 절대 경로이고 UNC·장치·상대 경로가 아닐 때만 받아들인다. 파일이 없으면 건너뛰고, OS/2 `fsType`에 0x0002(삽입 금지)나 0x0100(부분집합 금지)이 있으면 넣지 않고 못 찾은 글자로 센다. 후보 파일은 64 MB까지 읽고 재분석 지점은 거부하며 로그에는 파일 이름만 적는다. 가나는 일본어 글꼴 후보(Yu Gothic, Meiryo)가 있으면 그 글꼴로, 없으면 번들 글꼴로 그린다. 어느 글꼴에도 없는 글자는 인코더가 빈 사각형을 직접 그린다(Freesentation의 `.notdef`는 윤곽이 비어 있다). CLI와 화면의 저장 결과 배너는 그 글자 수를 경고하고 필요한 글꼴을 안내한다.
- **고지**: `THIRD-PARTY-NOTICES.txt`에 두 글꼴의 라이선스 전문을 그대로 넣는다. Pretendard의 라이선스는 예약 글꼴 이름 "Pretendard"를 선언하고, Freesentation은 이름표의 저작권 줄(`Copyright © 2024 PT&`)이 라이선스 파일과 달라 둘 다 적는다.

## 형식별 설계

### XLSX

- `rust_xlsxwriter`로 내용이 있는 모든 시트(요약·항목별 결과·조치 내역)를 쓴다. XLSX는 글자만 담는 리포트로, 그림은 넣지 않고 증적 그림은 리포트 폴더의 파일과 HTML·PDF·HWPX에만 둔다. 항목 시트는 값이 있는 열만 일정한 순서로 고르고, 값이 없는 칸은 `-`로 채워 행마다 열이 비지 않게 한다. 긴 글은 줄을 바꾸게 하며, 첫 표의 첫 열과 머리글을 고정하고 머리글에 거르기를 단다. 머리글·본문·표 테두리·고지 문단·항목 상태 칸의 색과 제목 크기·굵게는 HTML 리포트 스타일시트를 따른다.
- 인쇄는 가로 방향, 쪽 폭에 맞추기, 머리글 행 반복으로 설정해 Excel에서 바로 인쇄되게 한다.
- 항목에 그림이 있으면 항목별 결과 표의 마지막 열 뒤에 증적 열을 둔다. 첫 그림은 그 항목 행에, 나머지는 같은 열의 아래 내용 행들에 폭 240픽셀 안팎으로 비율을 지켜 넣고 그 행 높이를 맞춘다. 그림은 `rust_xlsxwriter`의 `Image::new_from_buffer`로 PNG 그대로 넣는다.
- 값은 모두 문자열 셀로 쓴다. 문자열은 CSV와 달리 `'`를 앞에 붙이지 않아도 `=`·`+`·`-`·`@`로 시작해도 수식이 되지 않는다.
- 문서 속성의 만든 시각은 점검 시각으로 지정한다. 기본값은 현재 시각이라 같은 리포트에서도 바이트가 달라진다.
- 글꼴 이름은 [글꼴](#글꼴) 절을 따른다.

### HWPX

- rhwp가 저장하는 일곱 part 구조를 기본으로 한다. `mimetype`(압축 없이 첫 항목), `version.xml`, `META-INF/container.xml`, `META-INF/manifest.xml`, `Contents/content.hpf`, `Contents/header.xml`, `Contents/section0.xml`이다. 한글이 저장한 파일에는 `settings.xml`, `META-INF/container.rdf`, `Preview/*`가 더 있다. 머리말·꼬리말은 별도 파일이 아니라 `section0.xml` 첫 문단의 `<hp:ctrl>`에 든다.
- `version.xml`의 `xmlVersion`은 `1.5`로 고정한다. 한글 13.0이 저장한 파일과 rhwp의 저장기가 쓰는 값이다. 한글은 선언된 판본에 따라 물리 여백과 줄 간격의 배율을 바꾸므로 길이는 그 판본의 배율로 쓴다.
- `content.hpf`에는 제목과 언어만 쓴다. 한글은 만든 계정과 시각도 적지만 파일에 계정 이름을 남기지 않기로 했다.
- `header.xml`에는 글꼴(이름만), 표 테두리, 글자 모양, 문단 모양을 쓰고 `section0.xml`이 그 id를 참조한다. 길이는 HWPUNIT(1/7200인치)이고 A4는 59528×84186이며, 쪽 여백은 위·아래·왼쪽·오른쪽 모두 10 mm(2835), 머리말·꼬리말은 0이다. 본문 글자색·표 테두리와 머리글 바탕·고지 문단의 바탕과 왼쪽 막대·항목 제목의 상태 색과 아래 여백은 HTML 리포트 스타일시트를 따른다. HWPX로 표현하지 못하는 둥근 모서리·두 단 격자·빈 쓰기 줄은 억지로 흉내 내지 않는다.
- 표는 `repeatHeader="1"`로 머리글 행을 쪽마다 반복한다. 항목은 제목 행을 두 열에 병합한 두 열 표 박스로 쓰고 항목 사이에 빈 문단을 둔다. 항목 그림은 항목 표 안의 두 열을 병합한 행에 `<hp:pic>`으로 넣어 본문 폭과 높이 안에서 비율을 지키고, PNG는 `BinData/imageN.png`에 두며 `content.hpf` manifest에 `isEmbeded="1"` 항목을 더해 `<hc:img binaryItemIDRef>`가 그 id를 가리키게 한다. 문자 필터는 [구조](#구조)의 것을 쓴다.
- ZIP은 `zip` crate로 쓰고 항목 시각은 1980-01-01로 고정한다. 한글이 저장한 파일도 같은 값이다. `zip`은 `rust_xlsxwriter`와 같은 조합(`default-features = false`, `deflate`)만 켜고 9.0.5 이상을 쓴다.

### PDF

- PDF 1.7을 직접 쓴다. 쪽은 A4이고 여백은 HTML 인쇄의 14 mm를 따른다. 제목 크기와 h2 밑줄, 두 단 dl 격자, 항목 카드(상태 색 왼쪽 띠·둥근 모서리·안쪽 여백·쪽 나눔), 표 머리글 색과 테두리와 줄바꿈하지 않는 첫 열, 고지 문단, 빈 쓰기 줄, 본문 글자색은 HTML 리포트 스타일시트를 따른다. 표의 나머지 열은 남은 폭을 비율로 나눈다.
- 글꼴은 Type0(`Identity-H`)으로 넣는다. 쓴 글자의 글리프만 `subsetter`로 남기고, 글자 폭은 원래 글꼴에서 읽은 자리 폭을 `advance × 1000 / unitsPerEm`으로 고쳐 `/W`에 쓰고(글꼴의 `unitsPerEm`이 2048과 1000으로 섞인다), 글리프를 유니코드로 되돌리는 `ToUnicode`를 넣어 검색과 복사가 되게 한다.
- 부분집합에서는 글리프 번호가 다시 매겨지고 `.notdef`가 0번이다. 부분집합에는 `cmap`이 없으므로 쪽 내용의 문자열은 원래 글리프 번호를 새 번호로 바꿔 쓴다.
- 글리프 번호, 글자 폭, 삽입 허용은 `skrifa` 0.44로 읽는다. 잠금 파일에 이미 있는 버전이고 Windows 빌드에는 새로 들어간다. `ttf-parser`는 유지 관리가 끝난 상태이므로 직접 의존성으로 넣지 않는다([의존성과 보안 유지 관리](security.md)).
- 번들 글꼴에 없는 글자는 [글꼴](#글꼴) 절의 규칙으로 대체 글꼴에서 찾고, 대체 글꼴도 같은 방식으로 부분집합으로 넣는다. 어느 글꼴에도 없는 글자는 빈 사각형을 직접 그린다.
- 숫자 셀은 오른쪽 정렬(`Align::End`)로 그린다. 인코더는 GSUB을 적용하지 않으므로 Pretendard의 기본 숫자는 폭이 다르다(고정 폭 숫자 `tnum`은 GSUB에만 있다).
- 쪽 배치는 문단 줄바꿈, 표 셀의 줄바꿈과 행 높이, 쪽 나눔(머리글 행 반복, 한 쪽보다 큰 행은 나눔), 머리말·꼬리말과 쪽 번호를 정한다. 줄바꿈은 글자 폭을 재서 하고 닫는 문장 부호 앞에서는 끊지 않는다.
- 항목 그림은 PNG 머리글의 가로·세로만 읽어 본문 폭과 최대 높이 300pt 안에 비율을 지켜 배치하고 들어갈 자리가 없으면 새 쪽에서 시작한다. PDF는 `png` 0.17로 RGB로 풀어 Flate 이미지 XObject(`/Subtype /Image /ColorSpace /DeviceRGB /BitsPerComponent 8`)로 넣고 쪽 내용에서 `q w 0 0 h x y cm /ImN Do Q`로 그린다. 같은 문서는 그림이 있어도 같은 바이트를 낸다.
- 메타데이터는 제목, 언어, 만든 시각, 만든 프로그램뿐이다.

### 인쇄

- 화면의 "인쇄" 단추에서 `PrintDlgExW`로 프린터를 고른다. 쪽 목록을 프린터 장치 컨텍스트에 그린다(`StartDocW`·`StartPage`·`ExtTextOutW`·`EndPage`·`EndDoc`). 쪽 목록은 PDF와 같은 글자 색·카드 테두리·두 단 위치를 실어 오고 테두리 사각형과 둥근 모서리를 GDI로 그린다. 글꼴과 벡터 출력은 프린터 드라이버가 맡고 라스터화하지 않는다.
- 글자의 가로 위치는 PDF와 같은 계산값을 쓴다. 글꼴 대체가 있는 줄은 글꼴마다 `HFONT`를 바꿔 각 글자를 계산한 위치에 그려서 인쇄의 줄바꿈과 쪽 수가 PDF와 같다. 쪽 목록의 그림 연산은 같은 배치 위치에 GDI `StretchDIBits`로 그린다.
- 프린터 선택과 그리기는 한 작업 스레드에서 한다. `PrintDlgExW`는 작업 스레드에서 COM을 초기화한 뒤 띄우고, 장치 컨텍스트는 같은 스레드에서 만들고 쓰고 닫는다. 인터페이스 스레드는 인쇄 대화 상자가 열려 있어도 메시지를 계속 처리한다.
- `StartDocW`의 `lpszOutput`은 "Microsoft Print to PDF"일 때만 임시 고유 경로로 넘기고, 실제 프린터에는 넘기지 않는다. 경로는 사용자 temp 아래에 예측할 수 없는 이름으로 새 디렉터리를 만들고 그 안에 고르며, `symlink_metadata()`가 NotFound이고 재분석 지점이 아닌지 확인한다. 출력 경로를 넘기면 스풀 출력이 프린터 포트 대신 그 파일로 간다. "Microsoft Print to PDF"는 출력 경로가 없거나 파일이 이미 있으면 파일 이름 대화 상자를 띄운다. 인쇄에 시간 상한을 두고 취소는 오류가 아닌 결과로 돌려준다.
- `PrintDlgExW`와 `StartDocW`에 쓰는 `windows` crate 기능 `Win32_UI_Controls_Dialogs`, `Win32_Graphics_Printing`을 루트 `Cargo.toml`에 더한다.

### CLI와 화면

- `audit report`는 `--format pdf|hwpx|xlsx`를 받고 확장자 `.pdf`, `.hwpx`, `.xlsx`도 형식으로 정한다. `audit apply --out`은 HTML·JSON·CSV만 쓰므로 이 세 확장자를 받지 않는다.
- `report::save`는 바이트도 쓴다. 덮어쓰기는 같은 폴더의 임시 파일에 다 쓴 뒤 대체하므로 쓰기가 실패해도 이전 리포트가 남는다.
- 번들 글꼴은 항상 있어 글꼴 때문에 PDF 만들기가 거절되지 않는다. 대체 글꼴에서도 찾지 못한 글자가 있으면 종료 코드는 0이고 경고 문구 `cli.audit.glyphsMissing`으로 그 수를 알린다.
- 화면의 제목 표시줄에는 점검 결과가 있을 때 "리포트 저장…" 단추와 "인쇄" 단추가 나타난다. 저장 대화 상자에서 자산 ID, 조치 전 결과, 첨부·촬영 화면, 이미지 표시 규칙, 관련 로그 요약과 원문 포함 여부를 고르고, 리포트가 공격에 쓰일 수 있음을 알린다([점검 구현 계획](kisa-audit-plan.md)의 개인정보와 보안 절). 저장하면 새 폴더에 여섯 리포트 형식과 증적 파일, `SHA256SUMS.txt`를 함께 쓴다. 결과는 배너로 알린다.
- 문구는 일곱 언어 모두에 넣고 `bun run i18n`으로 검사한다.

## 설정의 글꼴

- 설정 키는 `fontFamily`이고 값은 `system`(기본), `pretendard`, `freesentation`이다. 기본값은 지금 모습 그대로이다. `fontSize`처럼 `Preferences`에 두고 `settings/transfer.rs`의 `ALLOWED_PREFERENCES`에 더해 내보내기와 가져오기에 포함하며 진단 요약에 적는다. 알 수 없는 값은 `system`으로 읽는다.
- 설정 화면의 "글꼴 크기" 아래에 "글꼴" 카드를 두고 세 값 중에서 고른다.
- 고르면 다시 시작하지 않고 바로 적용되고 글자 크기를 바꿀 때처럼 테마를 다시 적용해 다시 그린다. `Segoe UI Variable Display`를 이름으로 직접 쓰는 곳은 `theme::display_font`를 거치게 하여 설정을 따른다.
- [설정 안내](../guide/settings.md)에 항목을 적고 [성능 측정](performance.md)의 측정 조건에는 기본 글꼴(시스템)을 쓴다고 적는다.

## 함께 고칠 문서

- [CLI 사용 설명](../guide/cli.md)의 `audit report` 행과 형식 설명, [기능 설명](../guide/features.md)의 리포트 저장 안내.
- [점검 화면](kisa-audit-ui.md)의 리포트 절(저장 단추와 대화 상자), [점검 구현 계획](kisa-audit-plan.md)의 리포트 절, [조치 명령](kisa-remediation-cli.md)의 `apply --out` 형식.
- [구조](../architecture/README.md)의 crate 표와 [기술 스택](../architecture/tech-stack.md)에 `goodgood-document`을 더한다. [의존성과 보안 유지 관리](security.md)에 `skrifa`를 직접 의존성으로 쓴다는 사실을 적는다.
- [로드맵](../roadmap.md)의 리포트 파일 형식 항목. 변경 기록은 버전 제목을 손으로 쓰지 않고 릴리스 때 `bun run release`가 만든 초안을 다듬는다.

## 참고 자료의 쓰임

| 자료 | 쓰임 | 제한 |
|---|---|---|
| [rhwp](https://github.com/edwardkim/rhwp) | HWPX 패키지 구조와 XML, 생성한 파일을 읽어 보는 검증 | **MIT**이다. 배포본 의존성으로 넣지 않는다. 저장소가 13.8 GB라 `git clone --filter=blob:none --sparse`로 필요한 경로만 받는다 |
| [ieumoffice](https://github.com/pblsketch/ieumoffice) | 오피스 없이 파일을 쓰는 구조의 참고. XLSX는 ZIP 위에 직접 쓰고 PDF는 저수준 작성 라이브러리를 쓴다 | **Apache-2.0**이다. 코드와 문구를 옮기지 않는다 |
| [Pretendard](https://github.com/orioncactus/pretendard) | 번들 글꼴. npm `pretendard` 1.3.9의 `dist/public/static/alternative` TTF 세 굵기 | **SIL OFL 1.1**이다. 고치지 않고 넣고 고지를 함께 배포한다 |
| [Freesentation](https://github.com/Freesentation/freesentation) | 번들 글꼴. `main`의 `Freesentation-2.001.zip`(커밋 `85ae41bf`, SHA-256 `73c859c9…aacd84`)에 든 TTF 세 굵기. 저장소의 최신 릴리스 표시는 v1.006이다 | **SIL OFL 1.1**이다. 고치지 않고 넣고 고지를 함께 배포한다 |
| 한글(Hancom Office Hangul 13.0)이 저장한 `.hwpx` | 패키지 구조와 단위, 표·글꼴 XML의 실제 모양 | 표본 파일은 저작권이 있어 저장소에 넣지 않는다 |

## 단계

| 단계 | 내용 | 완료 조건 |
|---|---|---|
| 0 | 시료 확인. 직접 쓴 HWPX와 PDF를 한 장씩 만든다 | HWPX가 한글에서 열리고 표와 글씨가 글꼴 이름대로 맑은 고딕으로 보인다(2026-12-28). PDF가 Windows PDF 렌더러와 Edge에서 열린다 |
| 1 | `goodgood-document`의 모델, XLSX, HWPX 인코더와 글꼴 번들 | HWPX를 되돌려 각 part가 정형 XML이고 참조하는 id가 모두 정의돼 있다. XLSX를 되읽어 시트 이름과 셀 값이 모델과 같다. 여섯 글꼴 파일을 풀어 SHA-256이 기록한 원본과 같다 |
| 2 | 쪽 배치와 PDF 인코더 | xref 오프셋이 모두 맞고 모든 스트림이 풀린다. 부분집합의 글리프 수가 고유 글리프 수에 `.notdef` 1개와 합성 글리프의 구성 글리프를 더한 값과 같고(글자마다 글리프 하나가 아니다) 쓴 글자가 모두 CID로 대응된다. `ToUnicode`가 글자를 되돌린다. 표 머리글이 쪽마다 반복된다. 번들 글꼴에 없는 글자가 대체 글꼴에서 나오고 어느 글꼴에도 없는 글자는 빈 사각형으로 그려진다 |
| 3 | 리포트 연결. 리포트를 문서로 옮기기, CLI `report --format pdf\|hwpx\|xlsx`와 확장자, `apply --out` 거부, `report::save`가 바이트를 쓰기, 타사 고지, CLI 문구 | CLI가 세 파일을 만들고 기존 형식의 결과는 같다. 세 파일을 풀어 되읽었을 때 민감한 값의 원문이 없고 `--include-sensitive`일 때 있다. 같은 리포트로 두 번 만든 세 파일의 SHA-256이 같다. `start.bat check`와 `check:security`를 통과한다 |
| 4 | 설정의 "글꼴". 설정 키, 내보내기·가져오기, 진단 요약, 화면 적용(글꼴 등록, 테마, 캐시 무효화), 일곱 언어 문구 | 설정에서 고른 글꼴이 모든 화면과 리포트에 적용된다. 격리된 테스트 창 캡처로 두 번들 글꼴을 배율 125%·150%, 글꼴 크기 최솟값·최댓값, 한국어·영어·일본어에서 확인하고 잘리는 열과 뭉개지는 글자가 없고 굵기 500 글자가 보통 글자와 구별되게 그려진다. 시작 시간, 시작 뒤 처음 그리는 시간, 설정을 바꾼 뒤 다음 프레임까지의 시간을 재어 [성능 측정](performance.md)의 기준선과 비교한다 |
| 5 | 화면과 인쇄. "리포트 저장…" 단추와 저장 대화 상자, "인쇄" 단추, `windows` crate 기능 2개, 일곱 언어 문구 | 격리된 테스트 창 캡처로 확인한다. `PrintDlgExW`는 별도 데스크톱을 만들고 전환하지 않은 채 `GetGUIThreadInfo`로 확인한다. "Microsoft Print to PDF"로 출력한 파일의 쪽 수와 글자가 같은 리포트의 PDF와 같다 |

- 0단계에서 한글을 띄우는 확인은 전환하지 않는 별도 데스크톱에서 하고 Windows.Graphics.Capture로 그 창만 캡처한다. rhwp의 `parse_hwpx`는 정형성 검사로만 쓴다. rhwp가 한글보다 너그러울 수 있으므로 rhwp에서 읽히는 것만으로 열린다고 보지 않는다.
- 1단계와 2단계의 테스트는 `goodgood-document`이 OS에 의존하지 않으므로 어느 플랫폼에서든 돈다. 글꼴이 필요한 테스트는 번들 글꼴을 그대로 쓴다.
- 작업 트리에서는 릴리스 빌드를 하지 않는다. 새 트리에서 개발 빌드와 릴리스 빌드를 처음부터 하면 디스크를 20 GB 가까이 쓰고 다른 작업자의 빌드와 공간을 두고 경쟁한다. 크기는 `work/int`에 합친 뒤 주 체크아웃의 `target`으로 한 번만 재고 `goodgood.exe`가 34.1 MiB에서 10 MB 이내로 늘었는지 본다.

## 구현 상태

| 부분 | 상태 |
|---|---|
| HWPX 시료를 한글에서 열어 보기 | 확인함(2026-12-28). 표와 글씨가 맑은 고딕으로 보인다 |
| XLSX 시료를 엑셀에서 열어 보기 | 확인함(2026-12-28). 표와 글씨가 정상으로 보인다 |
| `goodgood-document`의 모델, XLSX·HWPX 인코더, 글꼴 번들 | 구현함 |
| PDF 시료를 Windows PDF 렌더러로 그려 보기 | 확인함(2026-12-28). 두 쪽 모두 한글·굵은 제목·표 머리글·쪽 번호가 보인다 |
| PDF 인코더(쪽 배치 포함) | 구현함 |
| 리포트 연결과 CLI | 구현함. 실제 CLI로 세 파일 생성, 가림·원문 포함, 글꼴 설정 반영 확인 |
| 설정의 글꼴 항목 | 구현함. 격리 창 캡처로 카드와 Pretendard·Freesentation 전환 확인. Freesentation은 이름표 정규화 뒤 DirectWrite 해석 시험 통과 |
| 화면의 리포트 저장 단추와 인쇄 | 구현함. 격리 창 캡처로 단추와 저장 대화 상자 확인 |
