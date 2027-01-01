import assert from "node:assert/strict";
import { test } from "node:test";
import { renderInstaller, validateBuildInfo } from "../bundle.mjs";
test("installer escapes paths and carries native updater restart flags", () => {
  const text = renderInstaller(
    {
      productName: "GoodGood",
      publisher: "Test",
      version: "1.2.3-beta.1",
      homepage: "https://example.com",
      identifier: "dev.goodgood.test",
      copyright: "Test",
    },
    {
      binary: "C:\\a $b\\goodgood.exe",
      output: "C:\\out\\setup.exe",
      icon: "C:\\app.ico",
      hooks: "C:\\hooks.nsh",
      sizeKiB: 10,
    },
  );
  assert.ok(text.includes("C:\\a $$b\\goodgood.exe"));
  assert.ok(text.includes('!define VERSIONWITHBUILD "1.2.3.0"'));
  assert.ok(text.includes("--goodgood-launch-installed $R0"));
  assert.ok(!text.includes("WebView"));
  assert.ok(!text.includes("{{"));
});

test("installer protects plugin helpers with an administrator-only ACL", () => {
  const text = renderInstaller(
    {
      productName: "GoodGood",
      publisher: "Test",
      version: "1.2.3",
      homepage: "https://example.com",
      identifier: "dev.goodgood.test",
      copyright: "Test",
    },
    {
      binary: "C:\\build\\goodgood.exe",
      output: "C:\\out\\setup.exe",
      icon: "C:\\app.ico",
      hooks: "C:\\hooks.nsh",
      sizeKiB: 10,
    },
  );
  assert.ok(text.includes("SetNamedSecurityInfoW"));
  assert.ok(text.includes("ConvertStringSecurityDescriptorToSecurityDescriptorW"));
  assert.ok(text.includes('GoodGoodRequireProtected "$PLUGINSDIR\\goodgood-version.exe"'));
  assert.ok(text.includes('GoodGoodRequireProtected "$PLUGINSDIR\\goodgood-installer.exe"'));
  assert.ok(text.includes("GoodGoodHelperProtectionFailed"));
  for (const helper of ["goodgood-version.exe", "goodgood-installer.exe"]) {
    const protect = text.indexOf(`GoodGoodRequireProtected "$PLUGINSDIR\\${helper}"`);
    const execute = text.indexOf(`ExecWait '"$PLUGINSDIR\\${helper}"`);
    assert.ok(protect >= 0 && execute > protect, helper);
  }
  assert.ok(text.indexOf('GoodGoodRequireProtected "$PLUGINSDIR"') < text.indexOf('File "/oname=$PLUGINSDIR\\goodgood-version.exe"'));
});

test("installer rejects UNC install destinations", () => {
  const text = renderInstaller(
    {
      productName: "GoodGood",
      publisher: "Test",
      version: "1.2.3",
      homepage: "https://example.com",
      identifier: "dev.goodgood.test",
      copyright: "Test",
    },
    {
      binary: "C:\\build\\goodgood.exe",
      output: "C:\\out\\setup.exe",
      icon: "C:\\app.ico",
      hooks: "C:\\hooks.nsh",
      sizeKiB: 10,
    },
  );
  assert.ok(text.includes("GoodGoodLocalDriveOnly"));
});

test("installer keeps artifact metadata visible and package precedence separate", () => {
  const build = { version: "1.2.3", build: "1.2.3+672.g1234567", buildKind: "test", fileVersion: "1.2.3.672" };
  assert.equal(validateBuildInfo(build, "1.2.3"), build);
  const text = renderInstaller({ productName: "GoodGood", publisher: "Test", version: "1.2.3", homepage: "https://example.com", identifier: "dev.goodgood.test", copyright: "Test" },
    { build, binary: "C:/test/goodgood.exe", output: "C:/test/setup.exe", icon: "C:/test/icon.ico", hooks: "C:/test/hooks.nsh", sizeKiB: 10 });
  assert.ok(text.includes('!define VERSION "1.2.3"'));
  assert.ok(text.includes('!define DISPLAYVERSION "1.2.3+672.g1234567"'));
  assert.ok(text.includes('!define VERSIONWITHBUILD "1.2.3.672"'));
  assert.ok(text.includes('"ProductVersion" "${DISPLAYVERSION}"'));
  assert.ok(text.includes('"DisplayVersion" "${VERSION}"'));
  for (const change of [{version:"1.2.4"}, {buildKind:"development"}, {buildKind:"stable"}, {build:"1.2.3+../escape"}, {build:"1.2.3+a..b"}, {fileVersion:"1.2.3.65536"}, {fileVersion:"1.2.4.672"}])
    assert.throws(() => validateBuildInfo({...build,...change}, "1.2.3"));
  validateBuildInfo({version:"1.2.3",build:"1.2.3",buildKind:"stable",fileVersion:"1.2.3.0"}, "1.2.3");
  validateBuildInfo({version:"1.2.4-beta.1",build:"1.2.4-beta.1",buildKind:"test",fileVersion:"1.2.4.0"}, "1.2.4-beta.1");
});
