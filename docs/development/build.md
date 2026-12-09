# 빌드와 캐시

Windows 빌드는 `stable-x86_64-pc-windows-msvc`를 사용하며 저장소 디렉터리의 rustup override로 선택합니다. 릴리스 구성은 LTO를 켜고 VC 런타임을 정적으로 링크하며 시스템의 Universal CRT를 사용합니다. `build-support/windows-runtime.rs`가 애플리케이션, 서비스와 테스트의 런타임을 구성합니다.

GPUI는 표준 권한, PerMonitorV2 DPI 인식과 Common Controls를 선언하는 Windows manifest를 애플리케이션에 제공합니다. 애플리케이션 빌드 스크립트는 아이콘과 버전 리소스를 넣습니다. 앱 아이콘 `resources/icons/icon.ico`는 `node scripts/icons.mjs`가 크기별 PNG 프레임 `resources/icons/logo-<크기>.png`(16–64 px와 256 px)를 조립해 만들며 래스터화하지 않습니다. 작업 표시줄 아이콘 `resources/icons/taskbar.ico`는 빌드 스크립트가 리소스 2번으로 넣고 메인 창에 `WM_SETICON`으로 지정합니다. 인터페이스 로고는 같은 프레임을 쓰며, 장치 픽셀 64 미만은 그 크기를 넘지 않는 가장 큰 프레임을 가운데 맞추어 그리고, 64 px은 64 px 프레임을, 65 px 이상은 256 px 프레임을 장치 픽셀 크기로 줄여 그립니다. 아이콘을 다시 만들 때 쓰는 원본은 `resources/icons/source/`에 있습니다. `app-master-1254.png`는 1254 px 앱 아이콘 마스터이고 `taskbar-gg-master-1080.png`는 1080 px 투명 배경 GG 마스터입니다. 빌드와 런타임은 이 파일들을 읽거나 포함하지 않으며, `scripts/icons.mjs`도 이 원본이 아니라 크기별 프레임에서 아이콘을 조립합니다.

`scripts/build.mjs`는 먼저 작업 관리자 시작 프로그램과 복구 프로그램을 빌드한 뒤 `goodgood.exe`에 넣습니다. 서명 파이프라인은 `--skip-helpers`로 이미 서명한 보조 프로그램을 재사용합니다. `scripts/bundle.mjs`가 NSIS를 호출하며 설치 패키지는 `target/release/bundle/nsis`에 출력됩니다.

개발 스크립트는 `target/native-dev/runs`에서 사본을 시작하므로 컴파일러가 빌드 산출물을 계속 갱신할 수 있습니다. 프로젝트 검사는 별도 디렉터리 `target/rust-analyzer`를 사용합니다. 링커, `RUSTFLAGS` 또는 도구 체인을 바꾸면 의존성을 다시 컴파일합니다.

개발 구성은 의존성, `goodgood`과 `goodgood-core`에 `opt-level = 2`를 사용해 표 스크롤과 샘플링 성능을 함께 확보합니다. 프로젝트 코드는 역추적을 위해 줄 번호를 유지합니다. `cargo test`는 개발 구성을 물려받습니다.

개발 빌드의 DirectX 셰이더는 최적화를 켜고 디버그 정보를 유지합니다. 성능 대조에는 릴리스 빌드를 사용하며 창 크기, 화질과 표시 조건을 같게 맞춥니다.

의존성을 바꾼 뒤 node scripts/notices.mjs를 실행합니다. 버전 번호는 `bun run release`로만 바꿉니다.
