{ tny, nodejs }:
tny.overrideAttrs (old: {
  pname = "tny-tested";
  doCheck = true;
  nativeCheckInputs = [ nodejs ];
  checkTarget = "test";
})
