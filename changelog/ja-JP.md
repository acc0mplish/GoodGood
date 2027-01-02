# 更新履歴

[한국어](ko-KR.md) · [English](en-US.md) · [Español](es-ES.md) · [Deutsch](de-DE.md) · **日本語** · [Français](fr-FR.md) · [Русский](ru-RU.md)

GoodGood の各バージョンにおける、利用者向けの変更内容です。バージョン番号は、日付とその日のリリース順を付けた 2027.1.2-1 形式に従います。このファイルは[韓国語の更新履歴](ko-KR.md)を翻訳したもので、各項目が原文に対応しています。

## [2027.1.3-1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-6...v2027.1.3-1) - 2027-01-03

### 新機能

- トラフィックキャプチャ範囲とTLS復号化バイパスホストを設定する（[10ad6c0](https://github.com/acc0mplish/GoodGood/commit/10ad6c00f1d0948c4ffff8af030fad201cfc1f3e))
- **ui:** 連携ページを連携・トラフィック・APIデバッグの3つのタブに再配置します（[b18ea41](https://github.com/acc0mplish/GoodGood/commit/b18ea41b755bbef41eeaf9159f677fb885652336))
- **ui:** トラフィックリストにフロータイプのフィルターとバッジを追加します（[4fc6534](https://github.com/acc0mplish/GoodGood/commit/4fc6534967f1c4e56c7c382aa80c62cf52f9bc21))
- **ui:** トラフィックの詳細にSSEストリーム表示とリアルタイムイベント表示を追加する（[c745143](https://github.com/acc0mplish/GoodGood/commit/c745143705f742ce14b576dfc9c52df99d3bc528))
- 接続ページに最近終了した接続履歴とグループ接続の終了を追加する（[8ca3e0b](https://github.com/acc0mplish/GoodGood/commit/8ca3e0bce79e04ee7dcef6978e64e99d9e9d4684))
- **ui:** トラフィックブレークポイントでリクエストとレスポンスを編集して続行または中断する（[35491f4](https://github.com/acc0mplish/GoodGood/commit/35491f41a04fbf2f647b2db34db3fdadf3d3bdfc))
- **ui:** トラフィックのタイミングをプロキシ・ストリーム段階と終了理由に細分化する（[ad1a204](https://github.com/acc0mplish/GoodGood/commit/ad1a20486cd1ce46267d640fec816617a9aaa1d8))
- **ui:** WebSocketフレームリストに方向フィルターとページ読み込み・切り取り案内を追加する（[2af844f](https://github.com/acc0mplish/GoodGood/commit/2af844fb018b7065577f98e0b0c4f122be451665))
- **ui:** トラフィック CA の信頼状態の確認とキャプチャ点検の案内を追加する（[464b18e](https://github.com/acc0mplish/GoodGood/commit/464b18e947c511005dcdc10d07c0b31f849c7513))
- AIアクセスにトラフィックフロー範囲別の読み取りと監査記録を追加する（[1d100b8](https://github.com/acc0mplish/GoodGood/commit/1d100b872947dde9e8e2d7e85ac874aaebb6eb0a))
- プロキシ接続の案内文にコピー用コマンドとクライアントプロセスの表示を追加する（[52935b8](https://github.com/acc0mplish/GoodGood/commit/52935b86677f38313e5233c61b246ea6d40a0e8b))
- **ui:** トラフィックプロキシに一時停止と記録保管の上限設定を追加する ([5bcbdb5](https://github.com/acc0mplish/GoodGood/commit/5bcbdb5a637f5d2c4b14aefe63ff2508ccde979f))
- **ui:** トラフィック書き換えルールとローカルmock応答をサポートします（[fea822a](https://github.com/acc0mplish/GoodGood/commit/fea822af0f63a0665ef9a2d622e060dc029ef5bd))
- **ui:** トラフィックリクエストを編集して再送信し、新しいリクエストを作成します（[3ba2a6c](https://github.com/acc0mplish/GoodGood/commit/3ba2a6c511b4cfb97de744655fa5bd18b95551c3))

### 修正

- マージしたトラフィック試験の初期化に新しいフィールドを入力する（[6a49764](https://github.com/acc0mplish/GoodGood/commit/6a497649f8dbd8c69d694926828a3e5fb14e6d17))
- マージしたAIトラフィック試験の初期化に新しいフィールドを入力する（[2421c07](https://github.com/acc0mplish/GoodGood/commit/2421c0764d0ca3f1b3233781dfaa64cc8b65158d))
- マージされたトラフィック機能のClippy指摘とテストを整理する（[13b7fdf](https://github.com/acc0mplish/GoodGood/commit/13b7fdfdaa353b73028d2d7d3534bc40fec42add))
- 翻訳の代替パスがリンクのプレースホルダーを失わないようにする ([76c921e](https://github.com/acc0mplish/GoodGood/commit/76c921ea518c9d20a1a6ae9983964c2621b20c62))
- リリース日は韓国標準時を基準に計算する（[10101d1](https://github.com/acc0mplish/GoodGood/commit/10101d15cba2afabc52ab3cf2d6323a8a70d8a27))

## [2027.1.2-6](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-5...v2027.1.2-6) - 2027-01-02

### 新機能

- **ui:** 選択したアプリにのみプロキシを適用して実行する機能を追加します（[ff0fcda](https://github.com/acc0mplish/GoodGood/commit/ff0fcda84082a2eb8310724d2e32869dc3340c74)）

## [2027.1.2-5](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-4...v2027.1.2-5) - 2027-01-02

### 修正

- **ui:** Windows エクスプローラーが起動したプログラムをツリーの最上位に分離する ([2c5d7c9](https://github.com/acc0mplish/GoodGood/commit/2c5d7c9477291165047cb4ece11087104771a965))

## [2027.1.2-4](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-3...v2027.1.2-4) - 2027-01-02

### 新機能

- **ui:** プロセツツリーでアプリとサービスをまとめて、小計と数を表示します ([86769a7](https://github.com/acc0mplish/GoodGood/commit/86769a73d1d8c8e79b6ce262770369a00712ecb4))

### 修正

- ウェブサイトで日付と通し番号が付いたリリース変更履歴を読むことができる（[61cfc63](https://github.com/acc0mplish/GoodGood/commit/61cfc6324c3cc25665dd2ddf6c9657eb6f42e581)）
- Rust 1.101 Clippy の指摘を整理する（[9b78602](https://github.com/acc0mplish/GoodGood/commit/9b786020cb72d0d3a5ba7b6d47aa177658cb42b0)）
- CI環境の管理者実行でも監査テンプレートのテストが整理されるようにする（[041d122](https://github.com/acc0mplish/GoodGood/commit/041d1220b698b339425d3ab087fa916ea727c4a4)）

## [2027.1.2-3](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-2...v2027.1.2-3) - 2027-01-02

### 修正

- **ファイルパスとリンク追跡**：履歴ファイルと圧縮、電源・SMART マーカー、ルールイベント、インストール先、証跡フォルダー、更新インストーラーを開いたり書き込んだりするときにリパースポイントとハードリンクを確認し、管理者権限の GoodGood やインストーラーが別のファイルを上書きしないようにします。
- **一時ファイルと出力先**：EVTX のエクスポートと PDF 印刷は予測できない名前の新しいディレクトリーに出力し、インストーラーの補助プログラムは管理者専用 ACL のディレクトリーから実行します。
- **トラフィックプロキシ**：ヘッダー・チャンク行と WebSocket フレーム・断片メッセージにサイズ上限と桁溢れ検査を設け、悪意あるサイトがメモリを枯渇させたりプロキシを止めたりしないようにします。機密なクエリーパラメーター名はパーセントエンコードや大文字小文字に関係なく隠し、コピーした curl コマンドは PowerShell 向けに安全に引用します。
- **ブラウザー・監査・IPC**：PowerShell の監査画面はシステムのモジュールパスだけを使い、インポートしたイベントログはローカルのプロバイダーメタデータだけを使い、管理者権限では証跡レポートを標準権限の補助プロセスで開きます。AI ブリッジとサービスは応答したプロセスが同じ GoodGood の実行ファイルか確認し、占有されたサービスパイプ名は上限付きで再試行します。
- **その他の入力検証**：`WINDIR` と代替フォントパス、インストーラーの `/D` 先とファイルロック検索の UNC パスを検証し、ドロップされた `HDROP` ハンドルとコピーしたリストセルの数式トリガーを確認します。ウェブサイトのリリースビルドはポータブル実行ファイルの署名を検証します。

## [2027.1.2-2](https://github.com/acc0mplish/GoodGood/compare/v2027.1.2-1...v2027.1.2-2) - 2027-01-02

### 新機能

- **エクスプローラーのファイルメニュー**：Windows 10・11 の一般的な PC に限り、エクスプローラーのファイルとフォルダーの右クリックメニューに「このファイルを使用しているプロセスを検索」を追加し、選んだパスを GoodGood のファイル使用状況ダイアログで開きます。Windows Server ではメニューを登録せず、設定を切るか削除すると現在のユーザーに追加した項目だけを消します。 ([#136](https://github.com/acc0mplish/GoodGood/issues/136))
- **変更された設定**：設定ページの「既定値から変更された項目」に、現在値・既定値・分類とともに既定値と異なる設定だけを表示します。項目を押して該当する設定を開くか、項目ごと・全体を既定値に戻せます。 ([#137](https://github.com/acc0mplish/GoodGood/issues/137))
- **オーディオのショートカット**：すべてのマイクを一括でミュートし元の状態に戻す操作と、既定の再生・録音デバイスを次へ切り替える操作を任意のグローバルショートカットにできます。結果はフォーカスを奪わない通知で表示します。 ([#138](https://github.com/acc0mplish/GoodGood/issues/138))
- **環境変数エディター**：ユーザー・システムの環境変数と PATH を検証して編集し、保存前に自動バックアップして復元できます。システム変数は保存時だけ UAC で確認し、新しいプロセスに変更を通知します。 ([#139](https://github.com/acc0mplish/GoodGood/issues/139))
- **hosts エディター**：hosts ファイルのコメント・文字コード・改行を保って編集し、各行を検証して保存前に自動バックアップします。書き込みは UAC で確認し、外部で変更されていれば上書き前に知らせます。 ([#140](https://github.com/acc0mplish/GoodGood/issues/140))
- **通知の動作**：設定の通知セクションで、通知音、全画面アプリ使用中の通知の保留、トースト・バルーンの表示時間を設定します。 ([#141](https://github.com/acc0mplish/GoodGood/issues/141))
- **設定の自動バックアップ**：プロフィール切り替え・設定のインポート・更新の前に設定を自動でバックアップし、設定画面で日時・理由・バージョン付きの一覧から復元できます。 ([#142](https://github.com/acc0mplish/GoodGood/issues/142))
- **更新の表示**：更新がダウンロード可能・ダウンロード中・準備完了の間、トレイアイコンと設定アイコンに丸い点を表示します。スキップしたバージョンには点を表示しません。 ([#143](https://github.com/acc0mplish/GoodGood/issues/143))

### 修正

- **トラフィックプロキシのポート**：トラフィックプロキシのポートが使用中なら次の空きポートで自動的に開始し、実際のポートを知らせます。
- **プロセスのツリー**：ツリー表示を既定で完全に展開した状態で開き、子プロセスが隠れないようにします。
- **トラフィックのホスト状態**：ホスト状態の一覧を整列した表で表示し、選んだホストからすべてのホストに戻るボタンを置きます。

## [2027.1.2-1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.1...v2027.1.2-1) - 2027-01-01

### 修正

- **バージョン表示**：バージョン番号を日付とその日のリリース順で表示するようにします（例: `2027.1.2-1`）。更新確認と安定版の判定も同じ形式に従います。

## [2027.1.1](https://github.com/acc0mplish/GoodGood/compare/v2027.1.0...v2027.1.1) - 2027-01-01

### 新機能

- **セキュリティチェックの概要**：準拠率・脆弱・担当者確認・対処可能の数値を「チェック履歴とレポート」カードと同じ行に並べます。カードにはチェック基準、最後のチェック時刻と権限、前回からの準拠率の変化、レポート保存・対処の取り消し・履歴を見るボタンを置き、履歴では最近のチェック・対処・保存レポートを確認できます。（[#123](https://github.com/acc0mplish/GoodGood/issues/123)、[#124](https://github.com/acc0mplish/GoodGood/issues/124)）
- **ディスク容量の単位**：データと履歴の設定で、ディスク ボリューム・履歴の保存容量・フォルダー使用量の表示単位を自動、MB、MiB、GB、GiB から選べます。（[#130](https://github.com/acc0mplish/GoodGood/issues/130)）
- **セキュリティチェックの例外表示**：全項目一覧で例外理由が書かれた項目に「例外」バッジを表示し、理由を消すとバッジも消えます。（[#128](https://github.com/acc0mplish/GoodGood/issues/128)）

### 修正

- **セキュリティチェックの対処と出力**：対処の確認で自動対処の項目と手動確認の項目を分け、適用する項目が未選択のときは案内を表示します。印刷ボタンを削除し、例外理由が空の場合は HTML レポートの例外理由欄を出力しません。（[#125](https://github.com/acc0mplish/GoodGood/issues/125)、[#126](https://github.com/acc0mplish/GoodGood/issues/126)、[#127](https://github.com/acc0mplish/GoodGood/issues/127)）
- **XLSX レポート**：概要・項目別結果・対処履歴のシートをすべて文字で保存し、値のない列は省き、空のセルは `-` で埋めて列をそろえます。証跡画像はレポートフォルダーと HTML・PDF・HWPX にのみ残します。
- **設定とダイアログ**：スタートアップと通知領域の強制終了ショートカットの翻訳されたタイトルと説明を直し、警告履歴とシステム状態スナップショットのダイアログが開くようにします。（[#129](https://github.com/acc0mplish/GoodGood/issues/129)、[#131](https://github.com/acc0mplish/GoodGood/issues/131)、[#135](https://github.com/acc0mplish/GoodGood/issues/135)）
- **プロセスとトラフィック**：プロセス詳細のスレッド一覧を既定で折りたたみ、名前列を削除し、展開時は高さを制限してスクロールできるようにします。停止後のトラフィック プロキシは入力欄が空でも保存済みまたは既定のポートで開始します。（[#133](https://github.com/acc0mplish/GoodGood/issues/133)、[#134](https://github.com/acc0mplish/GoodGood/issues/134)）
- **概要ページの整理**：ナビゲーションと開始ページの選択から概要ページを外し、保存された概要の開始設定はプロセスページで開きます。（[#132](https://github.com/acc0mplish/GoodGood/issues/132)）

## [2027.1.0](https://github.com/acc0mplish/GoodGood/compare/v2026.12.5...v2027.1.0) - 2027-01-01

### 新機能

- **ポータブル版の自動更新**：ポータブル版は新しいバージョンを自動でダウンロードし、終了時にインストールします。更新後は既存のインスタンスに引き継がず新しいバージョンを別に起動し、設定で終了時の自動インストールをオフにできます。
- **プロセス一覧とツリー**：複数のプロセスを選んでタスクの終了、効率モード、優先度、一時停止をまとめて適用します。ツリーの自動折りたたみの深さと折りたたんだ親の子孫合計を設定し、完全一致と `/正規表現/` 検索、修飾子のヘルプを使えます。 （[#96](https://github.com/acc0mplish/GoodGood/issues/96)、[#101](https://github.com/acc0mplish/GoodGood/issues/101)、[#102](https://github.com/acc0mplish/GoodGood/issues/102)、[#107](https://github.com/acc0mplish/GoodGood/issues/107)）
- **プロセス詳細のスレッド**：プロセス詳細にスレッド一覧とスレッドごとの CPU 使用率・優先度・状態を表示します。詳細を閉じるとスレッドの読み取りを止めます。 （[#112](https://github.com/acc0mplish/GoodGood/issues/112)）
- **モニターとトレイ**：タスクバーモニターをセカンダリモニターに表示し、文字のコントラスト・色・背景の帯を設定します。指標ごとに名前・色・小数桁・配置・使用/全体の形式を選び、P/E/LP E コアと GPU エンジン別の使用率、ボリューム使用率を指標に追加します。トレイの数字アイコンに温度・VRAM・ディスク・バッテリーなどの任意の指標を表示し、デスクトップモニターとマウスオーバーカードに上位プロセスを表示します。 （[#98](https://github.com/acc0mplish/GoodGood/issues/98)、[#104](https://github.com/acc0mplish/GoodGood/issues/104)、[#106](https://github.com/acc0mplish/GoodGood/issues/106)、[#109](https://github.com/acc0mplish/GoodGood/issues/109)、[#110](https://github.com/acc0mplish/GoodGood/issues/110)、[#114](https://github.com/acc0mplish/GoodGood/issues/114)、[#115](https://github.com/acc0mplish/GoodGood/issues/115)）
- **パフォーマンス・履歴・設定**：概要ダッシュボードを開始ページに選び、メモリ使用量のツリーマップとコア種別・L3 キャッシュ群による論理プロセッサの折りたたみを追加します。履歴のプロセス一覧にメモリ増加傾向のバッジを表示し、サービスの依存関係を見て依存サービスとまとめて停止し、ボリュームのフォルダー別使用量を確認できます。仕事・ゲーム・省電力・サーバー向けのプリセットがあるプロファイルを保存して切り替えます。 （[#92](https://github.com/acc0mplish/GoodGood/issues/92)、[#97](https://github.com/acc0mplish/GoodGood/issues/97)、[#99](https://github.com/acc0mplish/GoodGood/issues/99)、[#100](https://github.com/acc0mplish/GoodGood/issues/100)、[#103](https://github.com/acc0mplish/GoodGood/issues/103)、[#111](https://github.com/acc0mplish/GoodGood/issues/111)、[#113](https://github.com/acc0mplish/GoodGood/issues/113)）
- **トラフィック診断**：トラフィック要求を名前解決・接続・TLS・最初の応答・本文の受信に分けてボトルネックを表示し、失敗・繰り返す 5xx・遅い応答・証明書の期限切れ間近を根拠と確信度のある診断カードにまとめます。ドメインごとのエラー率と P50/P95/P99 の遅延を集計し、本文を含まない基準線を保存して変更前後を判定します。既知のサービス、機密情報の隠し方、ユーザー診断ルール、構造化 JSON、読み取り専用の AI アクセスツールを追加します。 （[#116](https://github.com/acc0mplish/GoodGood/issues/116)、[#117](https://github.com/acc0mplish/GoodGood/issues/117)、[#118](https://github.com/acc0mplish/GoodGood/issues/118)、[#119](https://github.com/acc0mplish/GoodGood/issues/119)、[#120](https://github.com/acc0mplish/GoodGood/issues/120)、[#121](https://github.com/acc0mplish/GoodGood/issues/121)、[#122](https://github.com/acc0mplish/GoodGood/issues/122)）
- **非表示中の警告**：ウィンドウが非表示または最小化の間に警告が発生すると、トレイの吹き出しで通知し、クリックするとパフォーマンスページを開きます。おやすみ時間帯はトーストと吹き出しを出さず、警告履歴だけに残します。 （[#105](https://github.com/acc0mplish/GoodGood/issues/105)）

## [2026.12.5](https://github.com/acc0mplish/GoodGood/compare/v2026.12.4...v2026.12.5) - 2026-12-31

### 新機能

- **AI アクセスとアクション**：AI 操作の確認ダイアログに残り時間と期限切れ時の自動終了、変更前の現在値、プロセス終了案では拒否を既定フォーカスにし取り消せない旨を表示します。AI アクセス設定では接続失敗時に再接続でき、最近の問い合わせを表示し、GoodGood が隠れているときは提案の到着を知らせます。([#76](https://github.com/acc0mplish/GoodGood/issues/76), [#77](https://github.com/acc0mplish/GoodGood/issues/77), [#78](https://github.com/acc0mplish/GoodGood/issues/78), [#79](https://github.com/acc0mplish/GoodGood/issues/79), [#80](https://github.com/acc0mplish/GoodGood/issues/80), [#84](https://github.com/acc0mplish/GoodGood/issues/84))
- **プロセス一覧**：プロセスを先頭に固定して固定のみ表示、管理者・署名なし・ネットワーク使用・ルール一致のクイック条件チップで強調・非表示、名前付きの検索・並べ替え・列構成プリセットを保存できます。([#86](https://github.com/acc0mplish/GoodGood/issues/86), [#87](https://github.com/acc0mplish/GoodGood/issues/87), [#94](https://github.com/acc0mplish/GoodGood/issues/94))
- **プロセス検査**：スレッド・ハンドル・モジュール・メモリ・環境のタブに接続とソケットのタブを追加し、プロセスの待ち受け・接続中のソケットを表示します。([#88](https://github.com/acc0mplish/GoodGood/issues/88))
- **使用量の基準・タスクトレイ・警告**：CPU・GPU・メモリ・ディスク・ネットワークの注意・危険基準を一か所で定め、表の色・警告・グラフの基準線が共有し、色の強調度を選べます。タスクトレイのアイコンは表示する指標を選べます。警告は 1 時間または今回の実行中だけ止められ、通知から上位プロセスを終了、ルール追加、ページへ移動できます。CPU 温度の警告基準は平均と最高コアから選べます。([#89](https://github.com/acc0mplish/GoodGood/issues/89), [#90](https://github.com/acc0mplish/GoodGood/issues/90), [#91](https://github.com/acc0mplish/GoodGood/issues/91))
- **履歴とグラフ**：履歴グラフで Shift+ドラッグした区間の最小・平均・最大と発生時刻、基準を超えた区間を表示し、グラフの格子をオン・オフできます。([#93](https://github.com/acc0mplish/GoodGood/issues/93), [#95](https://github.com/acc0mplish/GoodGood/issues/95))
- **レポート保存**：保存前に最終パス・内容・元の値を含むかを確認し、サブフォルダー名を編集できます。保存後は形式ごとの状態とサイズ、フォント欠落の警告、HTML・PDF・HWPX を開くボタンを表示します。([#82](https://github.com/acc0mplish/GoodGood/issues/82), [#83](https://github.com/acc0mplish/GoodGood/issues/83))
- **ログの全チャンネル**：読めなかったチャンネルを展開して名前と理由を確認し、権限設定や管理者として実行へ進めます。([#81](https://github.com/acc0mplish/GoodGood/issues/81))
- **ウェブサイト**：サイトを GitHub Pages で配信し、ホームのデモツアーに AI アクセスとプロセス操作の章、この章だけ再生、現在の対応範囲の案内を追加しました。([#85](https://github.com/acc0mplish/GoodGood/issues/85))

### 修正

- **HWPX レポートの画像**：Hancom Office で HWPX レポートの画像が表示されない問題を修正し、画像の領域・透明度・回転中心・空のテキストノードを直しました。
- **セキュリティ点検の画面証拠**：PC-05 はガイド対象のうち実行中のサービスのみを 1 画面の一覧で、PC-06 はインストールされたプログラム数とメッセンジャー候補の要約で撮影し、PC-09 はチェックボックス周辺だけを切り出し、PC-12 の自動ログオン画面も添付します。
- **ウェブページの文言**：ホームの待ち時間・曲線比較・貢献統計で数字の代わりにコードが表示される問題を修正しました。
## [2026.12.4](https://github.com/acc0mplish/GoodGood/compare/v2026.12.3...v2026.12.4) - 2026-12-31

### 新機能

- **レポート保存**：保存メニューを「レポートを保存…」の一つにまとめ、選んだフォルダーに HTML・CSV・JSON・PDF・HWPX・XLSX のレポートと、項目ごとの証拠、添付・撮影した画面、前後比較、関連ログをまとめて保存します。コマンドラインの証拠保存も同じ形式を使います。（[#71](https://github.com/acc0mplish/GoodGood/issues/71)）
- **ログフィルター**：ログページのチャンネルとレベルのフィルターに「すべて」を追加し、この PC で読み取れるすべてのチャンネル、すべてのレベル、セキュリティ監査の結果をまとめて表示します。
- **AI アクセス**：設定で AI クライアントが読み取り専用の MCP（stdio）サーバーとして GoodGood を照会することを許可します。プロセス・サービス・スタートアップ項目、履歴とプロセス履歴、ハードウェアセンサーとボリュームの空き容量を照会でき、設定画面に接続状態とクライアント設定用のコマンドを表示します。（[#72](https://github.com/acc0mplish/GoodGood/issues/72)、[#73](https://github.com/acc0mplish/GoodGood/issues/73)、[#74](https://github.com/acc0mplish/GoodGood/issues/74)）
- **AI によるプロセス操作**：AI クライアントが効率モード、優先度（リアルタイムを除く）、CPU アフィニティの変更、または単一プロセスの終了を提案すると、GoodGood が確認ダイアログを表示し、承認した場合にのみ `--mcp` ブリッジが実行します。設定の許可スイッチ 2 つは既定でオフで、実行前に PID・開始時刻・パスを再確認します。（[#75](https://github.com/acc0mplish/GoodGood/issues/75)）

### 修正

- **タスクバーのアイコン**：更新後にタスクバーに固定したアイコンが古いアイコンのまま残る問題を修正しました。起動時に、固定したショートカットのアイコンを新しい実行ファイルに合わせて更新します。
## [2026.12.3](https://github.com/acc0mplish/GoodGood/compare/v2026.12.2...v2026.12.3) - 2026-12-30

### 互換性のない変更

- **特権サービス**: プロセスルールの CPU 使用率上限に対応するため、サービスのプロトコルを 14 に上げました。インストーラーでアップグレードするとサービスも更新されます。ポータブル版の実行ファイルだけを差し替えた場合は、設定 → 権限で特権サービスを再インストールします。

### 新機能

- **コマンドパレット**: どのページでも Ctrl+K でページ、実行中のプロセス、サービス、待受ポート、設定項目、主なコマンドを検索して実行できます。矢印キー、Enter、Esc で操作でき、Ctrl+F の検索と競合しません。（[#45](https://github.com/acc0mplish/GoodGood/issues/45)）
- **プロセス一覧**: ウィンドウ選択ツールで画面のウィンドウを指定し、所有プロセスを探せます。起動したばかりのプロセスと終了したばかりのプロセスを短く強調し、待受ポート列と実行ファイルの状態バッジ（ディスクにない、一時フォルダー・未署名）を表示します。（[#46](https://github.com/acc0mplish/GoodGood/issues/46)、[#47](https://github.com/acc0mplish/GoodGood/issues/47)、[#55](https://github.com/acc0mplish/GoodGood/issues/55)、[#70](https://github.com/acc0mplish/GoodGood/issues/70)）
- **プロセス検査**: モーダルダイアログの代わりに一覧の下のドッキングパネルで開き、別のプロセスに切り替えて比較できます。環境変数タブ、音声再生の表示とミュート・音量調整、実行ファイルの SHA-256 計算・コピーと外部照会リンクを追加しました。（[#48](https://github.com/acc0mplish/GoodGood/issues/48)、[#61](https://github.com/acc0mplish/GoodGood/issues/61)、[#63](https://github.com/acc0mplish/GoodGood/issues/63)、[#64](https://github.com/acc0mplish/GoodGood/issues/64)）
- **プロセスルール**: ルールに CPU 使用率の上限（10–95%）を追加し、Windows ジョブオブジェクトで制限します。（[#60](https://github.com/acc0mplish/GoodGood/issues/60)）
- **履歴**: 履歴グラフをドラッグした範囲に拡大し、Ctrl+ホイールや +/− キーで時間軸を拡大・縮小できます。拡大した範囲は時点の照会と CSV 出力にも一貫して適用されます。（[#50](https://github.com/acc0mplish/GoodGood/issues/50)）
- **パフォーマンス**: センサーごとのセッション最小・最大値とリセットボタン、選択した GPU を使うプロセス一覧、ディスク表示のボリュームごとの使用量バーと空き容量不足の警告を表示します。（[#53](https://github.com/acc0mplish/GoodGood/issues/53)、[#54](https://github.com/acc0mplish/GoodGood/issues/54)、[#66](https://github.com/acc0mplish/GoodGood/issues/66)）
- **ディスクとデバイス**: ディスク詳細に SMART 概要のコピーと日次の変化履歴を追加し、デバイスページでドライバーストアの古いパッケージ・重複パッケージと使用容量を診断します。（[#67](https://github.com/acc0mplish/GoodGood/issues/67)、[#68](https://github.com/acc0mplish/GoodGood/issues/68)）
- **接続**: 接続をアプリ・プロセスごとにまとめて表示し、新しく開いた接続をしばらく強調します。（[#52](https://github.com/acc0mplish/GoodGood/issues/52)）
- **ログ**: 複数の .evtx ファイルを時刻順にまとめて開き、表示タイムゾーンを切り替え、フィルターのプリセットを保存できます。インストール・テキストログに一致行の分割リスト、行ブックマーク、複数ハイライターを追加しました。（[#56](https://github.com/acc0mplish/GoodGood/issues/56)、[#57](https://github.com/acc0mplish/GoodGood/issues/57)）
- **トラフィック**: .har ファイルを読み込んでオフラインで表示し、リクエストを再送信したり、2 つのリクエストのヘッダーと本文を比較したりできます。（[#58](https://github.com/acc0mplish/GoodGood/issues/58)）
- **コンテナ**: Compose プロジェクトごとにまとめて表示し、選択したコンテナのポート、マウント、ネットワーク、再起動ポリシー、最近の使用量を読み取り専用パネルで確認できます。（[#59](https://github.com/acc0mplish/GoodGood/issues/59)）
- **通知とデスクトップ**: 継続時間条件を付けたリソースしきい値の通知と通知履歴、時間指定のスリープ防止タイマー、全画面アプリの実行中にデスクトップモニターを自動で隠す機能を追加しました。前面のアプリを即時終了するグローバルショートカットは既定でオフです。（[#51](https://github.com/acc0mplish/GoodGood/issues/51)、[#62](https://github.com/acc0mplish/GoodGood/issues/62)、[#49](https://github.com/acc0mplish/GoodGood/issues/49)、[#69](https://github.com/acc0mplish/GoodGood/issues/69)）
- **システム状態スナップショット**: 基準スナップショットと現在の状態を比較し、スタートアップ項目、サービス、待受ポート、プロセスの追加・削除・変更を表示します。JSON で保存・読み込みできます。（[#65](https://github.com/acc0mplish/GoodGood/issues/65)）

### 修正

- **監査レポート**: レポートの保存と印刷に添付画面と Windows 画面の撮影画像を含め、保存メニューを 1 つにまとめました。脆弱・手動確認の項目に例外理由を入力でき、印刷が止まる問題とログ項目画面から戻る操作を修正しました。
- **証跡画像**: 透かしを対角線上の 3 か所に減らし、保存ダイアログがメインウィンドウの上に開き、2 回目の保存もできるようにしました。
- **措置レビュー**: 措置レビューダイアログを 30% 広げ、一覧と措置前後の値を見やすくしました。

## [2026.12.2](https://github.com/acc0mplish/GoodGood/compare/v2026.12.1...v2026.12.2) - 2026-12-29

### 新機能

- **デバイスページ**： 接続されたデバイス、ドライバーの問題、マザーボード・BIOS・CPU・メモリーモジュールの情報を種類別に表示し、USB と PCIe の現在の速度と対応速度を比較して遅い接続を判定します。項目の絞り込みと並べ替え、デバイスマネージャーの起動、ハードウェア ID のコピーができます。（[#35](https://github.com/acc0mplish/GoodGood/issues/35)、[#36](https://github.com/acc0mplish/GoodGood/issues/36)、[#37](https://github.com/acc0mplish/GoodGood/issues/37)、[#38](https://github.com/acc0mplish/GoodGood/issues/38)）
- **デバイスの接続構造と記録**： コントローラー、ハブ、ポート、デバイスをツリーで表示し、空き USB ポートと外部ストレージの接続切断記録を表示します。切断記録は設定で有効にし、30 日後に削除され、パフォーマンスとログのページで同じデバイスへ移動できます。（[#40](https://github.com/acc0mplish/GoodGood/issues/40)）
- **デバイス一覧の保存**： デバイス一覧を CSV と HTML に保存し、画面のないサーバーでも `--cli devices` で同じ一覧を出力・保存します。シリアル番号、Bluetooth アドレス、コンピューター名、ユーザーが付けた名前は既定では含めません。（[#39](https://github.com/acc0mplish/GoodGood/issues/39)）
- **セキュリティ点検の対応**： セキュリティ点検の項目一覧のメニューと詳細から、その項目だけを選んだ対応確認ウィンドウを開いて適用・取り消しができます。対応機能は配布ビルドに既定で含まれます。手動確認の項目も警告を確認してから対応できます。（[#34](https://github.com/acc0mplish/GoodGood/issues/34)、[#43](https://github.com/acc0mplish/GoodGood/issues/43)）
- **設定のエクスポートとインポート**： 変更した設定と画面構成を `.json` ファイルでエクスポート・インポートし、コマンドラインからも使えます。インポートを終えると現在の画面にすぐ反映されます。（[#18](https://github.com/acc0mplish/GoodGood/issues/18)）
- **スタートアップの拡張**： 予約済みタスクと RunOnce、Winlogon、AppInit_DLLs、イメージ実行オプションなどの高度な自動実行の場所を読み取り専用で表示します。（[#20](https://github.com/acc0mplish/GoodGood/issues/20)、[#32](https://github.com/acc0mplish/GoodGood/issues/32)）
- **履歴の管理**： 選んだ期間のシステムとプロセスの履歴を CSV 二つにエクスポートし、過去の日付の履歴ファイルをバックグラウンドで圧縮してディスク使用量を減らします。（[#21](https://github.com/acc0mplish/GoodGood/issues/21)、[#33](https://github.com/acc0mplish/GoodGood/issues/33)）
- **プロセスの署名とメモリーダンプ**： 実行ファイルのデジタル署名の状態をプロセスの表と詳細に表示し、プロセスのメモリーダンプを作成・保存できます。（[#19](https://github.com/acc0mplish/GoodGood/issues/19)、[#22](https://github.com/acc0mplish/GoodGood/issues/22)）
- **サービスとネットワークの情報**： サービスのページでカーネルドライバーを区別して表示し、ネットワークの詳細にサブネット接頭辞長、既定のゲートウェイ、DNS サーバーを表示します。iSCSI ディスクの接続方式も正しく表示します。（[#23](https://github.com/acc0mplish/GoodGood/issues/23)、[#30](https://github.com/acc0mplish/GoodGood/issues/30)、[#31](https://github.com/acc0mplish/GoodGood/issues/31)）
- **スリープ中の収集**： Modern Standby 中は収集を止め、戻るとすぐに再開します。リモートデスクトップのセッションでは止めません。（[#17](https://github.com/acc0mplish/GoodGood/issues/17)）
- **設定と案内文**： 広いウィンドウでは設定カードを二列に並べ、長い案内文を短くして詳しい説明はツールチップに移しました。（[#1](https://github.com/acc0mplish/GoodGood/issues/1)、[#2](https://github.com/acc0mplish/GoodGood/issues/2)）

- **点検レポートの形式**：セキュリティ点検の結果を HTML、JSON、CSV、PDF、HWPX、XLSX の六形式で保存し、プリンターで印刷します。項目ごとの証拠画像と添付・撮影した画面をレポートに含めることができ、文書は HTML レポートと同じ色と構成を使います。設定の「フォント」で Pretendard または Freesentation を選ぶと、画面とレポートに同じフォントが使われます。
### 修正

- **画面の移動**： セキュリティ点検の項目表示に概要へ戻るボタンを追加し、ログで項目を開いた後も表示切替で主画面へ戻れるようにしました。（[#41](https://github.com/acc0mplish/GoodGood/issues/41)、[#42](https://github.com/acc0mplish/GoodGood/issues/42)）
- **権限のあるサービス**： サービスの呼び出し元の確認と、後片付け・復旧の処理を強化しました。（[#10](https://github.com/acc0mplish/GoodGood/issues/10)）
- **カーネルセンサー**： 一部のマザーボードでセンサー検出中にシステム全体が止まる問題と、AMD SMU センサー表の大きさの問題を修正しました。（[#5](https://github.com/acc0mplish/GoodGood/issues/5)、[#11](https://github.com/acc0mplish/GoodGood/issues/11)）
- **応答しないディスク**： 応答しないディスクが一つあると収集全体が止まる問題を修正しました。（[#8](https://github.com/acc0mplish/GoodGood/issues/8)）
- **ウィンドウと終了**： ウィンドウを開いたまま終了すると応答なしになる問題、画面管理者が停止している間にハンドルが増える問題、ファイルダイアログが見えず主ウィンドウが固まる問題を修正しました。（[#7](https://github.com/acc0mplish/GoodGood/issues/7)、[#24](https://github.com/acc0mplish/GoodGood/issues/24)、[#25](https://github.com/acc0mplish/GoodGood/issues/25)）
- **管理者権限の起動と非対話セッション**： ウィンドウを開けないセッションで異常終了する問題と、管理者権限で新しいタスクを実行するときにフォルダーや文書を開けない問題を修正しました。（[#6](https://github.com/acc0mplish/GoodGood/issues/6)、[#15](https://github.com/acc0mplish/GoodGood/issues/15)）
- **サービスの自動再起動**： サービスが予期せず終了したときに自動で再起動し、更新や削除の間は古いサービスが復活しないようにしました。（[#16](https://github.com/acc0mplish/GoodGood/issues/16)）
- **複数ユーザーのプロセス別ネットワーク収集**： 複数のユーザーが管理者権限で実行したときに、プロセス別のネットワーク収集が互いに途切れる問題を修正しました。（[#14](https://github.com/acc0mplish/GoodGood/issues/14)）
- **スタートアップの表示**： 非常に長い項目の後ろが見えなくなる問題と、大きな値や長いコマンドパスが切れる問題を修正しました。（[#12](https://github.com/acc0mplish/GoodGood/issues/12)）
- **診断ログと設定ファイルの個人情報**： 診断ログのパスと設定のエクスポート・インポートファイルに、アカウント名、コンピューター名、デバイスのシリアル番号が残らないようにしました。（[#13](https://github.com/acc0mplish/GoodGood/issues/13)、[#18](https://github.com/acc0mplish/GoodGood/issues/18)）
- **ハードウェアの表示**： 一部の NVMe と SATA ディスクで温度が表示されない問題と、停止したグラフィックカードのファンを 0 RPM と表示する問題を修正しました。（[#27](https://github.com/acc0mplish/GoodGood/issues/27)、[#28](https://github.com/acc0mplish/GoodGood/issues/28)、[#29](https://github.com/acc0mplish/GoodGood/issues/29)）
- **プロセスのネットワーク状態**： プロセス別のネットワーク収集が失敗したときに理由を画面に表示し、トレースセッションの空きができると収集を再開します。（[#26](https://github.com/acc0mplish/GoodGood/issues/26)）
- **デバイス一覧の保存**： 画面と保存・コマンドライン出力のデバイスグループと件数を合わせ、保存ファイルに読み取り時刻と Bluetooth モデルを残し、仮想マシンではメモリー速度を判定しません。（[#36](https://github.com/acc0mplish/GoodGood/issues/36)、[#37](https://github.com/acc0mplish/GoodGood/issues/37)、[#39](https://github.com/acc0mplish/GoodGood/issues/39)、[#40](https://github.com/acc0mplish/GoodGood/issues/40)）
- **設定のインポート、スタートアップ、履歴のエクスポート**： 設定のインポート結果を現在の画面にすぐ反映し、スタートアップの取得がネットワークパスで制限時間を超えないようにし、履歴エクスポートの二つのファイルを一緒に置き換えます。（[#18](https://github.com/acc0mplish/GoodGood/issues/18)、[#20](https://github.com/acc0mplish/GoodGood/issues/20)、[#32](https://github.com/acc0mplish/GoodGood/issues/32)、[#33](https://github.com/acc0mplish/GoodGood/issues/33)）
- **依存関係のセキュリティ**： セキュリティ勧告のあった heapless、serde_json、url を修正済みのバージョンに上げました。（[#9](https://github.com/acc0mplish/GoodGood/issues/9)）
- **点検画面の証跡**：PC-06、PC-07、PC-09、PC-10、PC-13、PC-14、PC-17 の Windows 画面を自動で撮影し、一覧で選んだ行が中央に来るようにします。
- **アップデート**: アップデートの確認とダウンロードは GitHub に直接接続して行い、高速化プロキシの設定を削除しました。アップデート情報が見つからない場合は、HTTP エラーではなく案内文を表示します。
- **トラフィックプロキシのポート**: ポート欄にアドレス（`127.0.0.1:8080`）や以前に保存された値が入っていてもポートを正しく読み取って動作し、既定のポートを 4663 に変更しました。1〜65535 の任意のポートを使用できます。

### 既知の制限

- **脆弱性への対応**： 対応機能はセキュリティ設定の変更と取り消しだけで、Windows 更新のインストールは含みません。実際のサーバーや仮想マシンで値を書き換えて元に戻す試験はまだ行っていません。（[#34](https://github.com/acc0mplish/GoodGood/issues/34)）
- **デバイスページ**： 実際のデバイスの接続・取り外し通知、スリープや取り外し後の切断記録、仮想マシンやさまざまなハードウェアでの速度判定は実機で確認する必要があります。（[#40](https://github.com/acc0mplish/GoodGood/issues/40)）
- **Windows Server**： セキュリティ点検、ログ、デバイスのページは Windows 11 でしか試験しておらず、Windows Server とドメイン環境ではまだ試験していません。
- **WSL の Docker**： WSL の中で動く Docker エンジンは表示しません。

## 2026.12.1 - 2026-12-27

### 新機能

- **ログ ページ**：Windows イベント ログを「主要なイベント」「まとめて表示」「すべて表示」で表示します。レベル、期間、ID、ソース、検索語で絞り込み、時間帯の棒グラフで範囲を選択できます。ログは読み取るだけです。（[1d29137](https://github.com/acc0mplish/GoodGood/commit/1d29137cd36fb7dc4836eb566763fe1695a8bd84)）
- **イベントの解説**：イベントを選択すると、本文、フィールド、XML、エラー コードの意味を表示します。セキュリティ ログのアカウントと接続元アドレスは、表示を選ぶまで隠します。（[7bef317](https://github.com/acc0mplish/GoodGood/commit/7bef317ad4e9c129bac6690441c67df50901e4e0)）
- **リアルタイムとログ ファイル**：新しいイベントをリアルタイムで表示します。保存した `.evtx` ファイル、Windows のセットアップ ログ、テキスト ログを開き、イベントを CSV または `.evtx` で保存します。（[ed9d3c4](https://github.com/acc0mplish/GoodGood/commit/ed9d3c4105090362e32d6af8f642ee958d9c4c43)、[5d4bde9](https://github.com/acc0mplish/GoodGood/commit/5d4bde92914b37524bec01e69055e1cebce05986)、[4676ea4](https://github.com/acc0mplish/GoodGood/commit/4676ea4b237667cd44f6ee037180dc578b252e54)）
- **関連ログを表示**：サービス、プロセス、セキュリティ点検の項目から、関連するイベントを直接開きます。（[1fe12d0](https://github.com/acc0mplish/GoodGood/commit/1fe12d02f6b92098476f37b2382db63dbcf6bfc0)）
- **セキュリティ点検ページ**：KISA 2026 の基準に基づき、Windows サーバーの 64 項目または PC の 18 項目を確認します。設定は読み取るだけです。管理者権限が必要な場合は、GoodGood を再起動して点検を続けます。（[85fed03](https://github.com/acc0mplish/GoodGood/commit/85fed0353a346f44b412952b40d8ac1f5e2f4fc4)、[637bdee](https://github.com/acc0mplish/GoodGood/commit/637bdee96849f083d22c15c4c3022911d9d512bd)）
- **証跡を保存**：点検結果を、項目ごとの画像、Windows の設定画面、関連ログの要約、HTML と CSV のレポート、SHA-256 の一覧として保存します。画像にはコンピューター名と時刻をタイトル バーまたは透かしで表示します。（[d365c81](https://github.com/acc0mplish/GoodGood/commit/d365c816d80580914cdbfaee6e19a9a8c5b21988)、[a2102ce](https://github.com/acc0mplish/GoodGood/commit/a2102ce71ab9ad67a371e3daf4dc1c6b91ab13b2)、[576f903](https://github.com/acc0mplish/GoodGood/commit/576f903a649fc6f74665983a0589ff027df34c09)、[3e9c5ac](https://github.com/acc0mplish/GoodGood/commit/3e9c5ac2a0acd832bc1dc67d79b31b83e142a72d)）
- **トラフィック表示**：接続ページで、GoodGood のプロキシを経由した HTTP、HTTPS、WebSocket の要求と応答を確認し、HAR で書き出します。接続の一覧にフィルターと詳細を追加しました。（[0604501](https://github.com/acc0mplish/GoodGood/commit/06045010837245a366a17a47f397b9efc0580c5a)）
- **コマンド ライン**：`goodgood.exe --cli` により、画面のないサーバーでシステムの要約、プロセス、サービス、接続、スタートアップ アプリ、セキュリティ点検を利用できます。（[0604501](https://github.com/acc0mplish/GoodGood/commit/06045010837245a366a17a47f397b9efc0580c5a)）
- **コンテナー ページ**：Docker コンテナーの状態と使用量を読み取り専用で表示します。このページは設定で有効にします。（[66bf2ef](https://github.com/acc0mplish/GoodGood/commit/66bf2efc368f9bc844f51acc1bc24379a42127d9)）
- **プロセスを検査**：プロセスのスレッド、ハンドル、モジュール、メモリを確認できます。（[6d8153c](https://github.com/acc0mplish/GoodGood/commit/6d8153ced4b578fb49eaa684454e417f2875890b)）
- **アプリごとのルール**：ルールでプロセッサ アフィニティ、コアの予約、電源プラン、スリープの防止を選択できます。アプリを終了すると、電源プランは元に戻ります。（[4805b5b](https://github.com/acc0mplish/GoodGood/commit/4805b5be46afbbf7e95ee88a68e1fbb10979fa2c)、[b3fffe4](https://github.com/acc0mplish/GoodGood/commit/b3fffe41a5734dcf512f99e064d74f7b3e7a3889)）
- **ルールのプレビューとイベント**：ルールを適用する前に結果を確認し、適用した記録を表示します。アプリは、インストール済みのプログラム、ファイル、フォルダーから選択できます。（[681f50f](https://github.com/acc0mplish/GoodGood/commit/681f50f9fa61982a0b387c3306ba9aaa601a7373)、[609987a](https://github.com/acc0mplish/GoodGood/commit/609987a6f3c27c6029aeea71c7324da97d15b0f6)）
- **検索条件**：プロセス、サービス、接続などの一覧を、フィールド、サイズの単位、範囲で絞り込みます。条件は and、or、かっこでつなげます。（[5ef1604](https://github.com/acc0mplish/GoodGood/commit/5ef16046ff5fdcf1eeead6d3d8b92e645fb87c6f)、[3821627](https://github.com/acc0mplish/GoodGood/commit/3821627de61c511d0269a414a5210ba07c511266)）
- **コピー**：「その他の操作」メニューから、表示中の一覧を表としてコピーします。行のメニューから、名前、パス、コマンド ラインなどをコピーします。（[a1c6d8f](https://github.com/acc0mplish/GoodGood/commit/a1c6d8f57b7e25fa453467af47c29e8e969fe77e)、[c8d7b09](https://github.com/acc0mplish/GoodGood/commit/c8d7b0976be0996dfd9f992e77a0498aa36afd16)）
- **新しいアイコン**：アプリのアイコンとロゴを変更しました。通知領域のアイコンの既定値は新しいロゴです。以前に選択したスタイルは維持されます。（[5bb5cda](https://github.com/acc0mplish/GoodGood/commit/5bb5cda81896a9d3c6250b11c831e51c645dbe1d)、[78323f8](https://github.com/acc0mplish/GoodGood/commit/78323f8340f7a2a9e13691bcca4685be07960d41)）
- **設定ページ**：幅の広いウィンドウでは、設定のカードを 2 列で表示します。（[10da8ce](https://github.com/acc0mplish/GoodGood/commit/10da8ce5429b8bc1c3e2cd0e409a6e299746e749)）

### 既知の制限

- **脆弱性の対処**：このバージョンは点検と証跡の保存だけに対応します。設定を変更して対処する機能は含まれていません。
- **Windows Server**：セキュリティ点検とログ ページは、Windows 11 でのみテストしました。Windows Server とドメイン環境では、まだテストしていません。
- **WSL の Docker**：WSL 内で動作する Docker エンジンは表示しません。

### その他

- **原版とライセンス**：GoodGood は [Argus](https://github.com/Ray-lea/Argus) をもとにした改変版です。原版と同じ AGPL-3.0-or-later ライセンスで配布します。
