use trycmd::TestCases;

#[test]
#[allow(clippy::expect_used)]
fn cli_trycmd() {
    let t = TestCases::new();
    t.register_bin(
        "scrapmf",
        std::path::Path::new(env!("CARGO_BIN_EXE_scrapmf")),
    );
    t.insert_var("[VERSION]", env!("CARGO_PKG_VERSION"))
        .expect("insert version var");
    t.case("tests/cmd/*.trycmd");
}
