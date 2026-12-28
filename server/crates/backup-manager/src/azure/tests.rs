use super::*;

const LINK: &str = "https://books.blob.core.windows.net/exchequer?sp=rcdl&st=2026-01-01T00:00:00Z\
                    &se=2028-01-01T00%3A00%3A00Z&spr=https&sv=2024-11-04&sr=c&sig=s3cret%3D";

#[test]
fn takes_a_containers_link_only() {
    let c = Container::new(&format!("{LINK}\n")).unwrap();
    assert_eq!(c.location(), "azure:books/exchequer");
    assert_eq!(
        c.blob("exchequer-1-v0034-4.0.1-dev.2+g1a.dump.age")
            .split_once('?')
            .unwrap()
            .0,
        "https://books.blob.core.windows.net/exchequer/exchequer-1-v0034-4.0.1-dev.2%2Bg1a.dump.age"
    );
    let local = "http://127.0.0.1:10000/devstoreaccount1/copies?sig=x";
    assert_eq!(
        Container::new(local).unwrap().location(),
        "azure:devstoreaccount1/copies"
    );
    let refused = |link: &str| Container::new(link).err().unwrap();
    for bad in [
        "",
        "sp=rcdl&sig=s3cret",
        &LINK.replace("https:", "http:"),
        &LINK.replace("/exchequer", ""),
        &LINK.replace("/exchequer", "/exchequer/one.dump"),
        &LINK.replace("sig", "gis"),
    ] {
        let said = refused(bad);
        assert!(said.contains("isn't a container's"), "{bad}: {said}");
        assert!(!said.contains("s3cret"));
    }
    assert!(refused(&LINK.replace("sp=rcdl", "sp=cdl")).contains("Read, Create, Delete and List"));
    // Its permissions are in the container's access policy.
    assert!(Container::new(&LINK.replace("sp=rcdl", "si=copies")).is_ok());
}

#[test]
fn reads_lists() {
    let head = "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?>\
                <EnumerationResults ServiceEndpoint=\"https://x/\" ContainerName=\"c\">";
    let empty = listing(&format!(
        "{head}<Blobs /><NextMarker /></EnumerationResults>"
    ))
    .unwrap();
    assert!(empty.blobs.all.is_empty() && empty.next.is_empty());
    let two = listing(&format!(
        "{head}<Prefix>exchequer-</Prefix><Blobs>\
         <Blob><Name>a</Name><Properties><Etag>0x1</Etag><Content-Length>12</Content-Length>\
         <AccessTier>Cold</AccessTier></Properties><OrMetadata /></Blob>\
         <Blob><Name>b</Name><Properties><Content-Length>7</Content-Length></Properties></Blob>\
         </Blobs><NextMarker>more</NextMarker></EnumerationResults>"
    ))
    .unwrap();
    let got: Vec<_> = two
        .blobs
        .all
        .iter()
        .map(|b| (b.name.as_str(), b.properties.bytes))
        .collect();
    assert_eq!(got, [("a", 12), ("b", 7)]);
    assert_eq!(two.next, "more");
    assert!(listing("<html>").is_err());
}
